use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use uuid::Uuid;

/// A long-lived Python interpreter that keeps ONE shared namespace across every
/// cell, so variables/imports/functions defined in one cell are visible in the
/// next (proper notebook semantics). See the file for the protocol.
const DRIVER: &str = include_str!("kernel_driver.py");

const RESULT_PREFIX: &str = "__PRISM_RESULT__";
const STREAM_PREFIX: &str = "__PRISM_STREAM__";

pub struct KernelManager {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    kernel_id: String,
    execution_count: usize,
    /// Longest a cell may run. `None`, the default, is as long as it needs.
    timeout: Option<Duration>,
    /// Number of the last request, which its reply must carry.
    request: u64,
    /// Current interpreter PID, shared so the API can SIGINT a running cell
    /// without taking the kernel lock (which a running execute() holds).
    pid: Arc<AtomicI32>,
}

/// Resolves once to whichever interpreter actually exists on this machine's
/// PATH. Modern systems (a fresh macOS install, many current Linux distros,
/// minimal container images) commonly ship only `python3`, not a bare
/// `python` alias -- hardcoding `Command::new("python")` meant the kernel
/// could never start on any such machine, always surfacing the misleading
/// "Kernel not available. Install ipykernel" message even when ipykernel was
/// installed and importable under `python3`. Checked python3 before python
/// since that's the modern, unambiguous name.
pub fn python_binary() -> &'static str {
    static RESOLVED: OnceLock<&'static str> = OnceLock::new();
    *RESOLVED.get_or_init(|| {
        for candidate in ["python3", "python"] {
            if std::process::Command::new(candidate)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return candidate;
            }
        }
        "python3"
    })
}

/// `PRISMNOTE_CELL_TIMEOUT`, in seconds. Unset, zero or invalid is no limit.
fn cell_timeout(value: Option<&str>) -> Option<Duration> {
    let seconds = value?.trim().parse::<u64>().ok()?;
    (seconds > 0).then(|| Duration::from_secs(seconds))
}

impl KernelManager {
    pub fn new() -> Result<Self> {
        // Verify python is available before we commit to a long-lived process.
        let check = std::process::Command::new(python_binary())
            .arg("-c")
            .arg("print('ok')")
            .output();
        if check.is_err() || !String::from_utf8_lossy(&check?.stdout).contains("ok") {
            return Err(anyhow!("python not found on PATH"));
        }

        let (child, stdin, stdout) = Self::spawn_process()?;
        let pid = Arc::new(AtomicI32::new(child.id().map(|p| p as i32).unwrap_or(0)));
        Ok(KernelManager {
            child: Some(child),
            stdin: Some(stdin),
            stdout: Some(stdout),
            kernel_id: Uuid::new_v4().to_string(),
            execution_count: 0,
            timeout: cell_timeout(std::env::var("PRISMNOTE_CELL_TIMEOUT").ok().as_deref()),
            request: 0,
            pid,
        })
    }

    /// Shareable handle to the live interpreter PID (0 when not running).
    pub fn pid_handle(&self) -> Arc<AtomicI32> {
        self.pid.clone()
    }

    fn spawn_process() -> Result<(Child, ChildStdin, BufReader<ChildStdout>)> {
        let mut child = Command::new(python_binary())
            .arg("-u") // unbuffered, so we see the result line immediately
            .arg("-c")
            .arg(DRIVER)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| anyhow!("failed to start python kernel: {}", e))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("no kernel stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("no kernel stdout"))?;
        Ok((child, stdin, BufReader::new(stdout)))
    }

    /// Restart the interpreter, wiping the shared namespace. Used after a timeout
    /// (the old process is left in an unknown state) and for explicit restarts.
    pub fn restart(&mut self) -> Result<()> {
        if let Some(mut c) = self.child.take() {
            let _ = c.start_kill();
        }
        let (child, stdin, stdout) = Self::spawn_process()?;
        self.pid
            .store(child.id().map(|p| p as i32).unwrap_or(0), Ordering::SeqCst);
        self.child = Some(child);
        self.stdin = Some(stdin);
        self.stdout = Some(stdout);
        self.execution_count = 0;
        Ok(())
    }

    pub async fn execute(&mut self, code: &str) -> Result<(Vec<String>, Vec<Value>)> {
        self.execute_streaming(code, None).await
    }

    /// Like `execute`, but forwards live output to `stream` as it happens.
    pub async fn execute_streaming(
        &mut self,
        code: &str,
        stream: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<(Vec<String>, Vec<Value>)> {
        let request = json!({ "op": "run", "code": code });
        let result = match self.timeout {
            Some(limit) => match tokio::time::timeout(limit, self.request(request, stream)).await {
                Ok(result) => result,
                Err(_) => {
                    // Still running, so a restart is the only way to stop it.
                    self.restart()?;
                    return Err(anyhow!(
                        "Execution timed out after {limit:?} — kernel restarted, all variables cleared."
                    ));
                }
            },
            None => self.request(request, stream).await,
        }?;
        self.execution_count += 1;
        let outputs = match result.get("outputs") {
            Some(Value::Array(outputs)) => outputs.clone(),
            _ => vec![],
        };
        Ok((vec![], outputs))
    }

    /// Send one request to the interpreter and wait for its reply. An
    /// interpreter that has died is replaced, so the next request works.
    async fn request(
        &mut self,
        mut request: Value,
        stream: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<Value> {
        let alive = matches!(self.child.as_mut().map(|c| c.try_wait()), Some(Ok(None)));
        if !alive {
            self.restart()?;
        }
        self.request += 1;
        request["id"] = json!(self.request);
        match self.exchange(&request, stream).await {
            Ok(reply) => Ok(reply),
            Err(e) => {
                self.restart()?;
                Err(anyhow!(
                    "The kernel stopped ({e}). It has been restarted and all variables cleared."
                ))
            }
        }
    }

    async fn exchange(
        &mut self,
        request: &Value,
        stream: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<Value> {
        let (Some(stdin), Some(stdout)) = (self.stdin.as_mut(), self.stdout.as_mut()) else {
            return Err(anyhow!("not running"));
        };
        // One line per request: newlines in the code are escaped by JSON.
        stdin.write_all(format!("{request}\n").as_bytes()).await?;
        stdin.flush().await?;

        let mut line = String::new();
        loop {
            line.clear();
            if stdout.read_line(&mut line).await? == 0 {
                return Err(anyhow!("it exited unexpectedly"));
            }
            if let Some(rest) = line.strip_prefix(RESULT_PREFIX) {
                let reply: Value = serde_json::from_str(rest.trim_end())?;
                // Anything else answers a request whose caller went away.
                if reply["id"] == request["id"] {
                    return Ok(reply);
                }
            } else if let Some(rest) = line.strip_prefix(STREAM_PREFIX) {
                if let (Some(tx), Ok(text)) = (&stream, serde_json::from_str(rest.trim_end())) {
                    let _ = tx.send(text);
                }
            }
        }
    }

    /// Snapshot user variables (for the variable explorer). Does not run user
    /// code or bump the execution counter.
    pub async fn inspect(&mut self) -> Result<Value> {
        let reply = self.request(json!({ "op": "inspect" }), None).await?;
        Ok(reply.get("inspect").cloned().unwrap_or(json!([])))
    }

    /// Run a Data Explorer query against the live namespace (schema/page/profile/
    /// aggregate). Like `inspect()`, it does not run user code or bump the counter.
    pub async fn explore(&mut self, req: Value) -> Result<Value> {
        let reply = self
            .request(json!({ "op": "explore", "req": req }), None)
            .await?;
        Ok(reply
            .get("explore")
            .cloned()
            .unwrap_or(json!({ "error": "no result" })))
    }

    pub fn execution_count(&self) -> usize {
        self.execution_count
    }

    pub fn kernel_id(&self) -> &str {
        &self.kernel_id
    }
}

impl Drop for KernelManager {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
    }
}

/// A single notebook's (or job's, or the system utility slot's) kernel,
/// plus its PID handle exposed separately so `kernel_interrupt` can signal
/// a running cell without taking the same lock `execute()` holds while it
/// runs.
#[derive(Clone)]
pub struct KernelHandle {
    pub manager: Arc<tokio::sync::Mutex<KernelManager>>,
    pub pid: Arc<AtomicI32>,
}

/// Per-key kernel isolation. Previously a single global `KernelManager` was
/// shared by every notebook on the server -- a real data-isolation bug: a
/// variable defined in one notebook was readable from any other notebook,
/// including across different logged-in users (reproduced live: `x = 42`
/// in one notebook, then `print(x)` in a brand-new unrelated notebook that
/// never defined it, printed `42`). Kernels are spawned lazily on first use
/// and never evicted -- bounded by how many distinct notebooks/jobs are
/// actually touched in a server's lifetime, which is a real, separate
/// resource-management improvement (idle eviction), not a correctness
/// requirement for isolation itself.
pub struct KernelRegistry {
    kernels: tokio::sync::RwLock<std::collections::HashMap<String, KernelHandle>>,
}

impl KernelRegistry {
    pub fn new() -> Self {
        Self {
            kernels: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        }
    }

    /// Reserved key for one-shot, stateless database/warehouse queries
    /// executed "via the kernel" (`db_query_py`/`warehouse_query_py`
    /// generate fully self-contained snippets -- connect, query, return a
    /// throwaway `_df` -- with no dependency on any notebook's variables).
    /// These get their own isolated kernel rather than either sharing a
    /// real notebook's namespace or paying process-spawn cost per query.
    pub const SYSTEM_KEY: &'static str = "__system__";

    /// Get this key's kernel, spawning a fresh one on first use.
    pub async fn get_or_spawn(&self, key: &str) -> Result<KernelHandle> {
        {
            let kernels = self.kernels.read().await;
            if let Some(h) = kernels.get(key) {
                return Ok(h.clone());
            }
        }
        let mut kernels = self.kernels.write().await;
        if let Some(h) = kernels.get(key) {
            return Ok(h.clone());
        }
        let manager = KernelManager::new()?;
        let pid = manager.pid_handle();
        let handle = KernelHandle {
            manager: Arc::new(tokio::sync::Mutex::new(manager)),
            pid,
        };
        kernels.insert(key.to_string(), handle.clone());
        Ok(handle)
    }

    /// Look up an already-spawned kernel without spawning a new one --
    /// used by endpoints (interrupt/restart/variables) that should report
    /// "kernel unavailable" for a notebook that has never executed a cell,
    /// matching the original single-kernel endpoints' behavior.
    pub async fn get(&self, key: &str) -> Option<KernelHandle> {
        self.kernels.read().await.get(key).cloned()
    }
}

impl Default for KernelRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_binary_resolves_to_a_real_runnable_interpreter() {
        // Regression test found via real-world benchmarking: this used to
        // hardcode Command::new("python"), which doesn't exist on this
        // machine (only python3 does) -- the kernel could never start,
        // always surfacing "Kernel not available. Install ipykernel" even
        // with ipykernel installed under python3.
        let bin = python_binary();
        let output = std::process::Command::new(bin)
            .arg("--version")
            .output()
            .unwrap_or_else(|e| panic!("resolved python binary '{bin}' is not runnable: {e}"));
        assert!(output.status.success(), "'{bin} --version' exited non-zero");
    }

    #[tokio::test]
    async fn different_keys_get_independent_kernels_with_isolated_namespaces() {
        // Regression test for a real, previously-shipped data-isolation bug:
        // every notebook shared ONE global KernelManager, so a variable
        // defined in one notebook was readable from any other, including
        // across different logged-in users. Verified here against real,
        // separately-spawned Python processes (not mocked) -- a variable
        // defined under one registry key must not exist under another.
        let registry = KernelRegistry::new();

        let notebook_a = registry.get_or_spawn("notebook-a").await.unwrap();
        {
            let mut k = notebook_a.manager.lock().await;
            k.execute("x = 42").await.unwrap();
        }

        let notebook_b = registry.get_or_spawn("notebook-b").await.unwrap();
        let (_, outputs) = {
            let mut k = notebook_b.manager.lock().await;
            k.execute("x").await.unwrap()
        };
        let rendered = format!("{outputs:?}");
        assert!(
            rendered.contains("NameError") || rendered.to_lowercase().contains("not defined"),
            "expected notebook-b to have its own, independent namespace with no \
             'x' defined -- got: {rendered}"
        );

        // Re-fetching the same key returns the SAME kernel (real state
        // persistence within one notebook, not a fresh process per call).
        let notebook_a_again = registry.get_or_spawn("notebook-a").await.unwrap();
        let (_, outputs) = {
            let mut k = notebook_a_again.manager.lock().await;
            k.execute("x").await.unwrap()
        };
        assert!(
            format!("{outputs:?}").contains("42"),
            "expected re-fetching notebook-a's kernel to see its own real, \
             previously-set x = 42"
        );
    }

    async fn run(k: &mut KernelManager, code: &str) -> String {
        let (_, outputs) = k.execute(code).await.unwrap();
        serde_json::to_string(&outputs).unwrap()
    }

    #[tokio::test]
    async fn output_from_subprocesses_is_captured_in_order() {
        let mut k = KernelManager::new().unwrap();
        // `printf` without a newline used to glue itself to the reply line and
        // hang the cell; `echo` output was lost.
        let code = "import os\nprint('a')\nos.system('printf b')\nprint('c')\n!echo d\n1";
        let out = run(&mut k, code).await;
        assert!(out.contains(r#"a\nbc\nd\n"#), "{out}");
    }

    #[tokio::test]
    async fn input_fails_at_once_and_the_kernel_carries_on() {
        let mut k = KernelManager::new().unwrap();
        assert!(run(&mut k, "x = 5\ninput()")
            .await
            .contains("not supported"));
        assert!(run(&mut k, "x").await.contains('5'));
    }

    #[tokio::test]
    async fn a_dead_kernel_is_replaced() {
        let mut k = KernelManager::new().unwrap();
        let error = k.execute("import os; os._exit(1)").await.unwrap_err();
        assert!(error.to_string().contains("restarted"), "{error}");
        assert!(run(&mut k, "6 * 7").await.contains("42"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupting_stops_a_cell_but_never_the_kernel() {
        let mut k = KernelManager::new().unwrap();
        run(&mut k, "x = 5").await;
        let pid = k.pid_handle().load(Ordering::SeqCst);
        let interrupt = move || {
            std::process::Command::new("kill")
                .args(["-INT", &pid.to_string()])
                .status()
                .unwrap()
        };
        interrupt(); // idle: used to kill it
        assert!(run(&mut k, "x").await.contains('5'));

        let stop = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            interrupt();
        });
        let out = run(&mut k, "import time\ntime.sleep(30)").await;
        stop.await.unwrap();
        assert!(out.contains("KeyboardInterrupt"), "{out}");
        assert!(run(&mut k, "x").await.contains('5'));
    }

    #[tokio::test]
    async fn an_abandoned_request_does_not_answer_the_next_one() {
        let mut k = KernelManager::new().unwrap();
        let slow = k.execute("import time\ntime.sleep(0.5)\n'old'");
        assert!(tokio::time::timeout(Duration::from_millis(200), slow)
            .await
            .is_err());
        let out = run(&mut k, "'new'").await;
        assert!(out.contains("new") && !out.contains("old"), "{out}");
    }

    #[tokio::test]
    async fn other_languages_run_or_say_what_is_missing() {
        let mut k = KernelManager::new().unwrap();
        assert!(run(&mut k, "__prism_language__('bash', 'echo $((6*7))')")
            .await
            .contains("42"));
        assert!(run(&mut k, "__prism_language__('cuda', '')")
            .await
            .contains("nvcc"));
    }

    #[test]
    fn cells_have_no_time_limit_unless_one_is_set() {
        assert_eq!(cell_timeout(None), None);
        assert_eq!(cell_timeout(Some("0")), None);
        assert_eq!(cell_timeout(Some("90")), Some(Duration::from_secs(90)));
    }
}
