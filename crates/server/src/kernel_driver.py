"""The Python side of a notebook kernel. Started by kernel.rs, which embeds it.

Reads one JSON request per line and answers each with one result line. Those
travel over private copies of stdin and stdout: descriptors 0, 1 and 2 belong
to the user's code, so nothing it reads or prints, including from subprocesses
and C libraries, can disturb the exchange.
"""

import sys, json, io, ast, base64, codecs, os, signal, subprocess, threading, traceback

_ns = {"__name__": "__main__"}

_requests = os.fdopen(os.dup(0), "r", encoding="utf-8")
_replies = os.fdopen(os.dup(1), "w", encoding="utf-8")
_reply_lock = threading.Lock()


def _reply(prefix, value):
    with _reply_lock:
        _replies.write(prefix + json.dumps(value) + "\n")
        _replies.flush()


class _Capture:
    """Everything written to one descriptor, sent on live and kept per cell."""

    _END = b"\0prismnote-end-of-cell\0"

    def __init__(self, fd):
        self.fd = fd
        read_end, write_end = os.pipe()
        os.dup2(write_end, fd)
        os.close(write_end)
        self.text = []
        self.ended = threading.Event()
        threading.Thread(target=self._read, args=(read_end,), daemon=True).start()

    def _read(self, read_end):
        decoder = codecs.getincrementaldecoder("utf-8")("replace")
        pending = b""
        while True:
            chunk = os.read(read_end, 65536)
            if not chunk:
                return
            pending += chunk
            while self._END in pending:
                before, pending = pending.split(self._END, 1)
                self._emit(decoder.decode(before))
                self.ended.set()
            # Hold back only what could be the start of the end marker.
            keep = next((n for n in range(min(len(self._END) - 1, len(pending)), 0, -1)
                         if self._END.startswith(pending[-n:])), 0)
            ready, pending = pending[:len(pending) - keep], pending[len(pending) - keep:]
            self._emit(decoder.decode(ready))

    def _emit(self, text):
        if text:
            self.text.append(text)
            _reply("__PRISM_STREAM__", text)

    def take(self):
        """The text written since the last call."""
        self.ended.clear()
        os.write(self.fd, self._END)
        self.ended.wait(5)
        text, self.text = "".join(self.text), []
        return text


_null = os.open(os.devnull, os.O_RDONLY)
os.dup2(_null, 0)
os.close(_null)
_stdout, _stderr = _Capture(1), _Capture(2)
sys.stdout = io.TextIOWrapper(os.fdopen(1, "wb", 0, closefd=False), encoding="utf-8", write_through=True)
sys.stderr = io.TextIOWrapper(os.fdopen(2, "wb", 0, closefd=False), encoding="utf-8", write_through=True)


class _NoInput(io.TextIOBase):
    def readable(self):
        return True

    def readline(self, *args):
        raise RuntimeError("input() is not supported in PrismNote. Put the value in a variable, or use prism.input(name).")

    read = readline


sys.stdin = _NoInput()

# "Stop cell" arrives as SIGINT. It must only ever interrupt a running cell:
# raised anywhere else it would end the kernel and lose every variable. Setting
# a handler also undoes an inherited SIG_IGN (nohup, &, services).
_running = False


def _on_interrupt(signum, frame):
    if _running:
        raise KeyboardInterrupt


signal.signal(signal.SIGINT, _on_interrupt)


def _shell(command, check=False):
    """Run a shell command, its output appearing as the cell's own."""
    status = subprocess.call(command, shell=True)
    if check and status:
        raise RuntimeError(f"Command exited with status {status}")


def _pip(arguments):
    import importlib, shlex
    subprocess.call([sys.executable, "-m", "pip", *shlex.split(arguments)])
    importlib.invalidate_caches()


# Languages other than Python run as a program of their own, so they do not
# share variables with other cells. Each entry lists alternatives: the program
# that must exist, then the commands to run ({src} and {out} are filled in).
_LANGUAGES = {
    "bash": (".sh", [("bash", ["bash {src}"]), ("sh", ["sh {src}"])]),
    "javascript": (".mjs", [("node", ["node {src}"]), ("deno", ["deno run -A {src}"]), ("bun", ["bun {src}"])]),
    "typescript": (".mts", [("deno", ["deno run -A {src}"]), ("bun", ["bun {src}"]), ("tsx", ["tsx {src}"]),
                            ("node", ["node --no-warnings --experimental-strip-types {src}"])]),
    "ruby": (".rb", [("ruby", ["ruby {src}"])]),
    "r": (".R", [("Rscript", ["Rscript {src}"])]),
    "julia": (".jl", [("julia", ["julia {src}"])]),
    "scala": (".scala", [("scala-cli", ["scala-cli run {src}"]), ("scala", ["scala {src}"])]),
    "go": (".go", [("go", ["go run {src}"])]),
    "zig": (".zig", [("zig", ["zig run {src}"])]),
    "mojo": (".mojo", [("mojo", ["mojo run {src}"])]),
    "rust": (".rs", [("rustc", ["rustc --edition 2021 -o {out} {src}", "{out}"])]),
    "cpp": (".cpp", [(cc, [cc + " -std=c++17 -O1 -o {out} {src}", "{out}"]) for cc in ("c++", "g++", "clang++")]),
    "cuda": (".cu", [("nvcc", ["nvcc -o {out} {src}", "{out}"])]),
}


def _run_language(language, source):
    import shutil, tempfile
    if language not in _LANGUAGES:
        raise RuntimeError(f"PrismNote cannot run {language} cells")
    ext, options = _LANGUAGES[language]
    steps = next((steps for program, steps in options if shutil.which(program)), None)
    if steps is None:
        names = " or ".join(program for program, _ in options)
        raise RuntimeError(f"Running this cell needs {names}, which was not found on this computer")
    with tempfile.TemporaryDirectory() as folder:
        src, out = os.path.join(folder, "cell" + ext), os.path.join(folder, "cell.exe")
        with open(src, "w", encoding="utf-8") as f:
            f.write(source)
        for step in steps:
            command = [part.format(src=src, out=out) for part in step.split()]
            status = subprocess.call(command)
            if status:
                raise RuntimeError(f"{os.path.basename(command[0])} exited with status {status}")


class _Markdown:
    def __init__(self, text):
        self.text = text

    def __repr__(self):
        return self.text

    def _repr_markdown_(self):
        return self.text


_ns.update(__prism_shell__=_shell, __prism_pip__=_pip,
           __prism_language__=_run_language, __prism_markdown__=_Markdown)


def _parse(src):
    """Parse a cell. If it is not plain Python, retry with notebook-style lines
    (`!command`, `%pip install x`, `pip install x`) turned into calls."""
    try:
        return ast.parse(src, "<cell>")
    except SyntaxError:
        lines = []
        for line in src.split("\n"):
            text = line.lstrip()
            indent = line[:len(line) - len(text)]
            words = text.lstrip("!%").split(None, 1)
            if text[:1] in ("!", "%", "p") and words and words[0] in ("pip", "pip3"):
                text = f"__prism_pip__({(words[1] if len(words) > 1 else '')!r})"
            elif text.startswith("!"):
                text = f"__prism_shell__({text[1:].strip()!r})"
            elif text.startswith(("%matplotlib", "%load_ext", "%autoreload", "%config")):
                text = "pass"  # Jupyter settings that have no effect here
            lines.append(indent + text)
        changed = "\n".join(lines)
        if changed == src:
            raise
        return ast.parse(changed, "<cell>")

# Pretty output + rich rendering by default. All optional — a missing library
# must never stop the kernel from starting.
def _bootstrap():
    try:
        import matplotlib
        matplotlib.use("Agg")   # headless: figures are captured, never displayed
    except Exception:
        pass
    try:
        import rich
        from rich import pretty
        pretty.install()
        _ns["rich"] = rich
        from rich.pretty import pprint as _pp
        _ns["pprint"] = _pp
    except Exception:
        from pprint import pprint as _pp
        _ns["pprint"] = _pp
    try:
        import pandas as pd
        pd.set_option("display.max_columns", 50)
        pd.set_option("display.width", 120)
        _ns["pd"] = pd
    except Exception:
        pass

    # Dynamic input widgets (Databricks dbutils.widgets-style). prism.input/slider/
    # select/checkbox render a control and return its current value; the value
    # persists across runs and is set by the UI before re-running the cell.
    class _Prism:
        def __init__(self):
            self._vals = {}
            self._widgets = []
        def _set(self, name, value):
            self._vals[name] = value
        def _w(self, spec, default):
            spec = dict(spec)
            val = self._vals.get(spec["name"], default)
            spec["value"] = val
            self._widgets.append(spec)
            return val
        def input(self, name, default=""):
            return self._w({"type": "text", "name": name}, default)
        def slider(self, name, min=0, max=100, default=None):
            return self._w({"type": "slider", "name": name, "min": min, "max": max},
                           default if default is not None else min)
        def select(self, name, options, default=None):
            opts = list(options)
            return self._w({"type": "select", "name": name, "options": opts},
                           default if default is not None else (opts[0] if opts else None))
        def checkbox(self, name, default=False):
            return self._w({"type": "checkbox", "name": name}, default)

        def secret(self, connection):
            """The password saved for a connection, so that code need not hold it."""
            for name in ("databases", "cloud_warehouses"):
                try:
                    path = os.path.join(os.path.expanduser("~"), ".prismnote", name + ".json")
                    with open(path, encoding="utf-8") as f:
                        for saved in json.load(f):
                            if saved.get("id") == connection:
                                return saved.get("password") or ""
                except FileNotFoundError:
                    pass
            raise LookupError("This database connection no longer exists. Add it again under Data Querying.")

        def query(self, connection, sql):
            """Run one statement and close the connection. Returns a DataFrame,
            or None for a statement that has no result, such as an INSERT."""
            import pandas
            try:
                cursor = connection.cursor()
                cursor.execute(sql)
                frame = None
                if cursor.description:
                    frame = pandas.DataFrame([tuple(row) for row in cursor.fetchall()],
                                             columns=[column[0] for column in cursor.description])
                if type(connection).__module__.split(".")[0] not in ("duckdb", "_duckdb"):  # commits by itself
                    connection.commit()
                if frame is None:
                    print("Done." if cursor.rowcount < 0 else f"Done, {cursor.rowcount} row(s) affected.")
                return frame
            finally:
                connection.close()
    _ns["prism"] = _Prism()

_bootstrap()

def _mime_bundle(val):
    """Build a Jupyter-style MIME bundle for a value (text + optional HTML +
    structured table data so the UI can chart it)."""
    bundle = {"text/plain": repr(val)}
    for method, mime in (("_repr_html_", "text/html"), ("_repr_markdown_", "text/markdown")):
        fn = getattr(val, method, None)   # pandas DataFrame, etc.
        if callable(fn):
            try:
                rendered = fn()
                if rendered:
                    bundle[mime] = rendered
            except Exception:
                pass
    # Structured payload for the chart switcher (DataFrames only, capped rows).
    try:
        import pandas as _pd
        if isinstance(val, _pd.DataFrame):
            bundle["application/vnd.prismnote.df+json"] = json.loads(
                val.head(500).to_json(orient="split", date_format="iso")
            )
    except Exception:
        pass
    return bundle

def _capture_figures(outputs):
    """Emit any open matplotlib figures as image/png display_data, then clear."""
    try:
        import matplotlib.pyplot as plt
    except Exception:
        return
    try:
        for num in plt.get_fignums():
            fig = plt.figure(num)
            data = {}
            buf = io.BytesIO()
            fig.savefig(buf, format="png", bbox_inches="tight", dpi=110)
            buf.seek(0)
            data["image/png"] = base64.b64encode(buf.read()).decode("ascii")
            # Also emit a vector copy so the Visualization Pane can offer crisp
            # zoom and SVG export (an edge over raster-only plot panes).
            try:
                sbuf = io.StringIO()
                fig.savefig(sbuf, format="svg", bbox_inches="tight")
                data["image/svg+xml"] = sbuf.getvalue()
            except Exception:
                pass
            outputs.append({
                "output_type": "display_data",
                "data": data,
                "metadata": {},
            })
        plt.close("all")
    except Exception:
        pass

def _user_traceback(error):
    """The traceback without the frames of this file."""
    frames = [frame for frame in traceback.walk_tb(error.__traceback__)
              if frame[0].f_globals is not globals()]
    lines = traceback.format_exception_only(type(error), error)
    if frames:
        lines = ["Traceback (most recent call last):\n", *traceback.StackSummary.extract(frames).format(), *lines]
    cause = error.__cause__ or (None if error.__suppress_context__ else error.__context__)
    if cause is not None:
        lines = [_user_traceback(cause), "\nWhile handling this, another error occurred:\n\n", *lines]
    return "".join(lines)


def _run(src):
    global _running
    outputs, last, val, error = [], None, None, None
    _ns.pop("__prism_explore_cache__", None)  # the cell can change what they read
    pr = _ns.get("prism")
    if pr is not None:
        pr._widgets = []  # collect widgets declared during this run
    try:
        _running = True
        tree = _parse(src)
        if tree.body and isinstance(tree.body[-1], ast.Expr):
            last = ast.Expression(tree.body.pop().value)
        if tree.body:
            exec(compile(tree, "<cell>", "exec"), _ns)
        if last is not None:
            val = eval(compile(last, "<cell>", "eval"), _ns)
        # Rendering a value runs its code too (a lazy query, say), so it can
        # still be stopped.
        shown = None if val is None else _mime_bundle(val)
    except SystemExit:
        val = None
    except BaseException as e:
        val, error = None, e
        tb = _user_traceback(e)
    finally:
        _running = False
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.flush()
        except Exception:
            pass
    if pr is not None:
        for w in getattr(pr, "_widgets", []):
            outputs.append({"output_type": "display_data",
                            "data": {"application/vnd.prismnote.widget+json": w}, "metadata": {}})
    for name, capture in (("stdout", _stdout), ("stderr", _stderr)):
        text = capture.take()
        if text:
            outputs.append({"output_type": "stream", "name": name, "text": [text]})
    _capture_figures(outputs)
    if error is not None:
        outputs.append({
            "output_type": "error",
            "ename": type(error).__name__,
            "evalue": str(error),
            "traceback": tb.splitlines(),
            "text": [tb],
        })
    elif val is not None:
        outputs.append({"output_type": "execute_result", "data": shown, "metadata": {}})
    return outputs

import types as _types
_HIDDEN = {"prism", "pd", "rich", "pprint"}

def _inspect():
    """Snapshot user-defined variables for the variable explorer."""
    out = []
    for name, v in list(_ns.items()):
        if name.startswith("_") or name in _HIDDEN:
            continue
        if isinstance(v, (_types.ModuleType, _types.FunctionType, _types.BuiltinFunctionType, type)):
            continue
        info = {"name": name, "type": type(v).__name__}
        try:
            if type(v).__name__ == "DataFrame":
                info["shape"] = list(v.shape)
                info["preview"] = f"DataFrame {v.shape[0]}x{v.shape[1]}: {list(v.columns)[:8]}"
            elif type(v).__name__ in ("ndarray",):
                info["shape"] = list(v.shape)
                info["preview"] = repr(v)[:120]
            elif hasattr(v, "__len__"):
                info["len"] = len(v)
                info["preview"] = repr(v)[:120]
            else:
                info["preview"] = repr(v)[:120]
        except Exception:
            info["preview"] = "<unrepresentable>"
        out.append(info)
    return out

def _as_dataframe(v):
    """Coerce a user value to a pandas DataFrame for exploration, or None."""
    import pandas as _pd
    if isinstance(v, _pd.DataFrame):
        return v
    # polars (best-effort)
    if type(v).__module__.startswith("polars") and hasattr(v, "to_pandas"):
        try:
            return v.to_pandas()
        except Exception:
            return None
    # numpy ndarray → DataFrame
    if type(v).__name__ == "ndarray":
        try:
            import numpy as _np
            a = _np.asarray(v)
            if a.ndim == 1:
                return _pd.DataFrame({"value": a})
            if a.ndim == 2:
                return _pd.DataFrame(a, columns=[f"c{i}" for i in range(a.shape[1])])
        except Exception:
            return None
    if isinstance(v, _pd.Series):
        return v.to_frame()
    return None


def _logical(s):
    """Logical type for a column. Accepts a Series (preferred, so we can sniff
    nested struct/array values) or a bare dtype."""
    import pandas as _pd
    dtype = s.dtype if hasattr(s, "dtype") else s
    if _pd.api.types.is_bool_dtype(dtype):
        return "bool"
    if _pd.api.types.is_numeric_dtype(dtype):
        return "number"
    if _pd.api.types.is_datetime64_any_dtype(dtype):
        return "datetime"
    # pyarrow-backed nested dtypes (DuckDB / pandas ArrowDtype)
    try:
        import pyarrow as _pa
        pat = getattr(dtype, "pyarrow_dtype", None)
        if pat is not None:
            if _pa.types.is_list(pat) or _pa.types.is_large_list(pat) or _pa.types.is_fixed_size_list(pat):
                return "array"
            if _pa.types.is_struct(pat) or _pa.types.is_map(pat):
                return "struct"
    except Exception:
        pass
    # object columns: sniff a non-null sample for Python list/dict (struct/array)
    if dtype == object and hasattr(s, "dropna"):
        for v in s.dropna().head(20):
            if isinstance(v, (list, tuple)):
                return "array"
            if isinstance(v, dict):
                return "struct"
            break
    return "string"


def _jsonable(x):
    """Make a scalar JSON-safe (handle NaN/NaT/numpy types)."""
    import pandas as _pd
    try:
        if x is None or (_pd.isna(x) if _np_isscalar(x) else False):
            return None
    except Exception:
        pass
    if hasattr(x, "item"):
        try:
            return x.item()
        except Exception:
            pass
    if isinstance(x, (int, float, str, bool)):
        return x
    return str(x)


def _np_isscalar(x):
    try:
        import numpy as _np
        return _np.isscalar(x) or x is None
    except Exception:
        return not hasattr(x, "__len__")


def _apply_filters(df, filters):
    import pandas as _pd
    for f in filters or []:
        col, op, val = f.get("col"), f.get("op"), f.get("value")
        if col not in df.columns:
            continue
        s = df[col]
        try:
            if op == "==":
                df = df[s == val]
            elif op == "!=":
                df = df[s != val]
            elif op == "<":
                df = df[s < val]
            elif op == "<=":
                df = df[s <= val]
            elif op == ">":
                df = df[s > val]
            elif op == ">=":
                df = df[s >= val]
            elif op == "contains":
                df = df[s.astype(str).str.contains(str(val), case=False, na=False)]
            elif op == "in":
                df = df[s.isin(val if isinstance(val, list) else [val])]
            elif op == "isnull":
                df = df[s.isna()]
            elif op == "notnull":
                df = df[s.notna()]
        except Exception:
            pass
    return df


def _duckdb_to_df(sql):
    """Run a DuckDB query and return a pandas DataFrame. DuckDB natively reads
    Parquet/CSV/JSON and, with extensions, Iceberg/Delta — so the Data Explorer
    works on open table/file formats, not just in-memory frames."""
    import duckdb as _ddb
    con = _ns.get("__prism_duck__")
    if con is None:
        con = _ddb.connect(database=":memory:")
        _ns["__prism_duck__"] = con
    # Fetched from the internet the first time, so only for a query that needs it.
    loaded = _ns.setdefault("__prism_duck_extensions__", set())
    text = sql.lower()
    for ext, sign in (("httpfs", "://"), ("iceberg", "iceberg_scan"), ("delta", "delta_scan")):
        if sign in text and ext not in loaded:
            loaded.add(ext)
            try:
                con.execute(f"INSTALL {ext}; LOAD {ext};")
            except Exception:
                pass
    # The notebook's DataFrames are tables here, under their own names.
    for name in _ns.pop("__prism_duck_tables__", []):
        con.unregister(name)
    tables = _dataframes()
    names = _ns["__prism_duck_tables__"] = []
    for name, frame in tables.items():
        try:
            con.register(name, frame)
            names.append(name)
        except Exception:
            pass  # a frame DuckDB cannot read; a query that needs it says so
    return con.execute(sql).fetch_df()


def _dataframes():
    """The notebook's own DataFrames by name."""
    import pandas as _pd
    return {name: v for name, v in list(_ns.items())
            if isinstance(v, _pd.DataFrame) and not name.startswith("_")}


def _tables():
    """Each DataFrame's columns, with a few values to recognise what they hold."""
    out = []
    for name, df in _dataframes().items():
        columns = []
        for i, c in enumerate(df.columns):
            s = df.iloc[:, i]
            columns.append({
                "name": str(c), "dtype": str(s.dtype), "nulls": int(s.isna().sum()),
                "samples": [str(v) for v in s.dropna().head(50)],
            })
        out.append({"name": name, "rows": int(len(df)), "columns": columns,
                    "mem_bytes": int(df.memory_usage(deep=True).sum())})
    return {"tables": out}


_READERS = ("read_csv", "read_parquet", "read_json", "read_excel", "read_table", "read_feather")


def _column_lineage(cells):
    """Which column came from which, from the assignments in the notebook's
    code. Only DataFrames that exist now are followed, and only what can be read
    from the code: a column that keeps its name, and `t["c"] = ...`."""
    frames = {name: [str(c) for c in df.columns] for name, df in _dataframes().items()}
    edges, seen = [], set()

    def add(source, target, operation, cell):
        key = (source, target, operation)
        if source != target and key not in seen:
            seen.add(key)
            edges.append({
                "source": {"table_id": source[0], "column_name": source[1]},
                "target": {"table_id": target[0], "column_name": target[1]},
                "operation": operation, "cell_id": cell,
            })

    def column(node):
        """(table, column) for `t["c"]` or `t.c`."""
        if isinstance(node, ast.Subscript) and isinstance(node.value, ast.Name):
            key = node.slice
            if isinstance(key, ast.Constant) and isinstance(key.value, str) and node.value.id in frames:
                return node.value.id, key.value
        if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name):
            if node.attr in frames.get(node.value.id, ()):
                return node.value.id, node.attr
        return None

    for cell in cells:
        source = cell.get("source") or ""
        if isinstance(source, list):
            source = "".join(source)
        try:
            tree = _parse(source)
        except SyntaxError:
            continue
        for node in ast.walk(tree):
            if not isinstance(node, ast.Assign):
                continue
            operation = " ".join(ast.unparse(node).split())[:200]
            used = list(ast.walk(node.value))
            for target in node.targets:
                into = column(target)
                if into:
                    for part in used:
                        origin = column(part)
                        if origin:
                            add(origin, into, operation, cell.get("id"))
                if not (isinstance(target, ast.Name) and target.id in frames):
                    continue
                tables = {n.id for n in used if isinstance(n, ast.Name) and n.id in frames}
                for table in sorted(tables - {target.id}):
                    for name in frames[target.id]:
                        if name in frames[table]:
                            add((table, name), (target.id, name), operation, cell.get("id"))
                for call in used:
                    reads = isinstance(call, ast.Call) and getattr(call.func, "attr", "") in _READERS
                    if reads and call.args and isinstance(call.args[0], ast.Constant):
                        for name in frames[target.id]:
                            add((str(call.args[0].value), name), (target.id, name), operation, cell.get("id"))
    return {"tables": [{"name": n, "columns": c} for n, c in frames.items()], "edges": edges}


def _read_file_sql(path):
    """Build a DuckDB scan expression for a file path based on its extension."""
    p = path.lower()
    q = path.replace("'", "''")
    if p.endswith(".parquet") or p.endswith(".pq"):
        return f"SELECT * FROM read_parquet('{q}')"
    if p.endswith(".csv") or p.endswith(".tsv") or p.endswith(".txt"):
        return f"SELECT * FROM read_csv_auto('{q}')"
    if p.endswith(".json") or p.endswith(".ndjson") or p.endswith(".jsonl"):
        return f"SELECT * FROM read_json_auto('{q}')"
    if p.endswith(".arrow") or p.endswith(".feather"):
        return f"SELECT * FROM read_parquet('{q}')"  # fallback; arrow often readable
    # An Iceberg table directory (has metadata/) — use iceberg_scan.
    return f"SELECT * FROM iceberg_scan('{q}')"


def _load_source(req):
    """Resolve a Data Explorer request to a pandas DataFrame from one of:
    - a live kernel variable  {"var": "df"}  or  {"source": {"kind":"var","name":"df"}}
    - a file (DuckDB)         {"source": {"kind":"file","path":"data.parquet"}}
    - a DuckDB SQL query      {"source": {"kind":"sql","query":"SELECT ..."}}
    Results for file/sql sources are cached in the kernel so paging is cheap."""
    src = req.get("source")
    if not src:
        name = req.get("var")
        v = _ns.get(name)
        if v is None:
            return None, f"variable '{name}' not found"
        df = _as_dataframe(v)
        return (df, None) if df is not None else (None, f"'{name}' is not tabular (got {type(v).__name__})")

    kind = src.get("kind")
    if kind == "var":
        v = _ns.get(src.get("name"))
        if v is None:
            return None, f"variable '{src.get('name')}' not found"
        df = _as_dataframe(v)
        return (df, None) if df is not None else (None, "not a tabular value")

    cache = _ns.setdefault("__prism_explore_cache__", {})
    key = json.dumps(src, sort_keys=True)
    if key in cache:
        return cache[key], None
    try:
        if kind == "file":
            df = _duckdb_to_df(_read_file_sql(src["path"]))
        elif kind == "sql":
            df = _duckdb_to_df(src["query"])
        else:
            return None, f"unknown source kind '{kind}'"
    except Exception as e:
        return None, str(e)
    cache[key] = df
    return df, None


def _sql_refs(query):
    """Best-effort extraction of upstream sources referenced by a DuckDB query:
    file readers (read_parquet/read_csv_auto/read_json_auto/iceberg_scan/
    delta_scan) and plain FROM/JOIN table names."""
    import re
    refs = []
    seen = set()
    for fn in ("read_parquet", "read_csv_auto", "read_csv", "read_json_auto",
               "read_json", "iceberg_scan", "delta_scan", "parquet_scan"):
        for m in re.finditer(fn + r"\(\s*'([^']+)'", query, re.IGNORECASE):
            t = m.group(1)
            if t not in seen:
                seen.add(t)
                refs.append({"type": fn, "target": t})
    for m in re.finditer(r"\b(?:from|join)\s+([A-Za-z_][\w.]*)", query, re.IGNORECASE):
        t = m.group(1)
        if t.lower() in ("read_parquet", "read_csv_auto", "read_csv", "read_json_auto",
                         "read_json", "iceberg_scan", "delta_scan", "parquet_scan"):
            continue
        if t not in seen:
            seen.add(t)
            refs.append({"type": "table", "target": t})
    return refs


def _file_format(path):
    p = path.lower()
    for ext, fmt in ((".parquet", "Parquet"), (".pq", "Parquet"), (".csv", "CSV"),
                     (".tsv", "TSV"), (".json", "JSON"), (".ndjson", "JSON"),
                     (".jsonl", "JSON"), (".arrow", "Arrow"), (".feather", "Arrow")):
        if p.endswith(ext):
            return fmt
    return "Iceberg/other"


def _explore(req):
    """Backend for the Data Explorer / Visualization Pane. Operates on a live
    variable, a DuckDB-readable file, or a DuckDB query; never executes
    arbitrary user code."""
    op = req.get("op")
    if op == "tables":
        return _tables()
    if op == "column_lineage":
        return _column_lineage(req.get("cells") or [])
    if op == "lineage":
        src = req.get("source")
        info = {}
        if not src:
            name = req.get("var")
            v = _ns.get(name)
            info = {"kind": "variable", "name": name, "obj_type": type(v).__name__ if v is not None else None}
        elif src.get("kind") == "var":
            v = _ns.get(src.get("name"))
            info = {"kind": "variable", "name": src.get("name"), "obj_type": type(v).__name__ if v is not None else None}
        elif src.get("kind") == "file":
            import os, datetime
            p = src.get("path", "")
            info = {"kind": "file", "path": p, "format": _file_format(p)}
            try:
                st = os.stat(p)
                info["size_bytes"] = int(st.st_size)
                info["modified"] = datetime.datetime.fromtimestamp(st.st_mtime).isoformat(timespec="seconds")
                info["exists"] = True
            except Exception:
                info["exists"] = False
        elif src.get("kind") == "sql":
            q = src.get("query", "")
            info = {"kind": "sql", "engine": "DuckDB", "query": q, "references": _sql_refs(q)}
        # attach the resolved shape so the UI can show "produces N×M"
        d, e = _load_source(req)
        if d is not None:
            info["shape"] = [int(d.shape[0]), int(d.shape[1])]
            info["columns"] = [str(c) for c in d.columns]
        return info

    df, err = _load_source(req)
    if err:
        return {"error": err}
    if df is None:
        return {"error": "could not load data source"}

    if op == "overview":
        # Table-level metadata — richer than a typical warehouse "details" pane.
        n = max(1, len(df))
        nulls_per_col = df.isna().sum()
        total_cells = int(df.shape[0]) * int(df.shape[1])
        total_nulls = int(nulls_per_col.sum())
        try:
            dup_rows = int(df.duplicated().sum())
        except Exception:
            dup_rows = None
        type_breakdown = {}
        for c in df.columns:
            lg = _logical(df[c])
            type_breakdown[lg] = type_breakdown.get(lg, 0) + 1
        # most-incomplete columns (highest null %), handy for data-quality triage
        worst = sorted(
            ({"name": str(c), "null_pct": round(100.0 * int(nulls_per_col[c]) / n, 2)} for c in df.columns),
            key=lambda d: d["null_pct"], reverse=True,
        )[:5]
        # statistical insights: fully-populated vs constant (zero-variance) columns
        complete_cols = int(sum(1 for c in df.columns if int(nulls_per_col[c]) == 0))
        constant_cols = 0
        for c in df.columns:
            try:
                if int(df[c].nunique(dropna=False)) <= 1:
                    constant_cols += 1
            except TypeError:
                pass
        return {
            "rows": int(df.shape[0]),
            "cols": int(df.shape[1]),
            "mem_bytes": int(df.memory_usage(deep=True).sum()),
            "total_cells": total_cells,
            "total_nulls": total_nulls,
            "null_pct": round(100.0 * total_nulls / max(1, total_cells), 2),
            "duplicate_rows": dup_rows,
            "type_breakdown": type_breakdown,
            "worst_columns": worst,
            "complete_columns": complete_cols,
            "constant_columns": constant_cols,
            "index_name": str(df.index.name) if df.index.name is not None else None,
        }

    if op == "describe":
        # One-pass per-column statistics table (a richer df.describe(include='all')).
        n = max(1, len(df))
        out = []
        for c in df.columns:
            s = df[c]
            lg = _logical(s)
            try:
                nulls = int(s.isna().sum())
            except (ValueError, TypeError):
                nulls = int(sum(1 for v in s if v is None))
            rec = {
                "name": str(c), "dtype": str(s.dtype), "logical": lg,
                "count": int(len(s) - nulls), "nulls": nulls,
                "null_pct": round(100.0 * nulls / n, 2),
            }
            try:
                rec["distinct"] = int(s.nunique(dropna=True))
            except TypeError:
                rec["distinct"] = int(s.dropna().astype(str).nunique())
            if lg == "number":
                sv = s.dropna()
                if len(sv):
                    rec.update({
                        "mean": _jsonable(sv.mean()), "std": _jsonable(sv.std()),
                        "min": _jsonable(sv.min()), "q1": _jsonable(sv.quantile(0.25)),
                        "median": _jsonable(sv.median()), "q3": _jsonable(sv.quantile(0.75)),
                        "max": _jsonable(sv.max()), "sum": _jsonable(sv.sum()),
                        "skew": _jsonable(sv.skew()) if len(sv) > 2 else None,
                        "kurtosis": _jsonable(sv.kurtosis()) if len(sv) > 3 else None,
                    })
            elif lg not in ("array", "struct"):
                try:
                    vc = s.value_counts(dropna=True)
                    if len(vc):
                        rec["top"] = _jsonable(vc.index[0])
                        rec["freq"] = int(vc.iloc[0])
                except TypeError:
                    pass
            out.append(rec)
        return {"columns": out, "n": int(len(df))}

    if op == "schema":
        cols = []
        n = max(1, len(df))
        for c in df.columns:
            s = df[c]
            nulls = int(s.isna().sum())
            cols.append({
                "name": str(c),
                "dtype": str(s.dtype),
                "logical": _logical(s),
                "null_count": nulls,
                "null_pct": round(100.0 * nulls / n, 2),
            })
        return {
            "shape": [int(df.shape[0]), int(df.shape[1])],
            "columns": cols,
            "mem_bytes": int(df.memory_usage(deep=True).sum()),
        }

    if op == "page":
        offset = int(req.get("offset", 0))
        limit = min(int(req.get("limit", 100)), 500)
        sub = _apply_filters(df, req.get("filters"))
        search = req.get("search")
        if search:
            mask = sub.apply(lambda r: r.astype(str).str.contains(str(search), case=False, na=False).any(), axis=1)
            sub = sub[mask]
        sort = req.get("sort") or []
        if sort:
            by = [s["col"] for s in sort if s.get("col") in sub.columns]
            asc = [s.get("dir", "asc") != "desc" for s in sort if s.get("col") in sub.columns]
            if by:
                sub = sub.sort_values(by=by, ascending=asc, kind="mergesort")
        total = int(len(sub))
        window = sub.iloc[offset:offset + limit]
        payload = json.loads(window.to_json(orient="split", date_format="iso"))
        # drop the pandas index from the split payload; keep columns + data
        return {"columns": [str(c) for c in payload["columns"]], "data": payload["data"], "total": total}

    if op == "profile":
        col = req.get("col")
        if col not in df.columns:
            return {"error": f"column '{col}' not found"}
        s = df[col]
        n = max(1, len(s))
        lg = _logical(s)
        # nulls in nested columns can be array-like; count element-wise safely
        try:
            null_count = int(s.isna().sum())
        except (ValueError, TypeError):
            null_count = int(sum(1 for v in s if v is None))
        null_pct = round(100.0 * null_count / n, 2)
        if lg in ("array", "struct"):
            sv = [v for v in s if v is not None]
            lens = [len(v) for v in sv if hasattr(v, "__len__")]
            keys = {}
            if lg == "struct":
                for v in sv[:1000]:
                    if isinstance(v, dict):
                        for k in v.keys():
                            keys[str(k)] = keys.get(str(k), 0) + 1
            return {
                "kind": "nested", "subtype": lg, "null_pct": null_pct,
                "count": len(sv),
                "min_len": min(lens) if lens else None,
                "max_len": max(lens) if lens else None,
                "avg_len": round(sum(lens) / len(lens), 2) if lens else None,
                "fields": sorted(keys.keys())[:30] if keys else None,
            }
        if lg == "number":
            sv = s.dropna()
            if len(sv) == 0:
                return {"kind": "number", "null_pct": null_pct, "hist": {"counts": [], "edges": []}}
            import numpy as _np
            counts, edges = _np.histogram(sv.values, bins=min(20, max(1, len(sv.unique()))))
            q = sv.quantile([0.25, 0.5, 0.75]).tolist()
            return {
                "kind": "number", "null_pct": null_pct,
                "min": _jsonable(sv.min()), "max": _jsonable(sv.max()),
                "mean": _jsonable(sv.mean()), "median": _jsonable(sv.median()),
                "std": _jsonable(sv.std()), "q": [_jsonable(x) for x in q],
                "hist": {"counts": [int(c) for c in counts], "edges": [float(e) for e in edges]},
            }
        if lg == "datetime":
            sv = s.dropna()
            return {
                "kind": "datetime", "null_pct": null_pct,
                "min": _jsonable(sv.min()) if len(sv) else None,
                "max": _jsonable(sv.max()) if len(sv) else None,
                "cardinality": int(sv.nunique()),
            }
        try:
            vc = s.value_counts(dropna=True).head(20)
            card = int(s.nunique(dropna=True))
            top = [{"value": _jsonable(idx), "count": int(cnt)} for idx, cnt in vc.items()]
        except TypeError:
            # unhashable values that slipped past the sniff — stringify them
            ss = s.dropna().astype(str)
            vc = ss.value_counts().head(20)
            card = int(ss.nunique())
            top = [{"value": idx, "count": int(cnt)} for idx, cnt in vc.items()]
        return {
            "kind": "category", "null_pct": null_pct,
            "cardinality": card, "top": top,
        }

    if op == "aggregate":
        dims = [d for d in (req.get("dims") or []) if d in df.columns]
        measures = req.get("measures") or []
        sub = _apply_filters(df, req.get("filters"))
        limit = min(int(req.get("limit", 5000)), 50000)
        if not measures:
            # no measures: just count rows per dim combo
            if dims:
                g = sub.groupby(dims, dropna=False).size().reset_index(name="count")
            else:
                g = __import__("pandas").DataFrame({"count": [len(sub)]})
        else:
            aggmap = {}
            rename = {}
            for m in measures:
                c, a = m.get("col"), m.get("agg", "sum")
                if c in sub.columns or a == "count":
                    aggmap.setdefault(c, []).append(a)
            if dims:
                g = sub.groupby(dims, dropna=False).agg(aggmap)
                g.columns = ["_".join(map(str, t)).strip("_") for t in g.columns.to_flat_index()]
                g = g.reset_index()
            else:
                agg_series = sub.agg(aggmap)
                g = __import__("pandas").DataFrame(agg_series).T.reset_index(drop=True)
                g.columns = [str(c) for c in g.columns]
        g = g.head(limit)
        payload = json.loads(g.to_json(orient="split", date_format="iso"))
        return {"columns": [str(c) for c in payload["columns"]], "data": payload["data"], "total": int(len(g))}

    return {"error": f"unknown op '{op}'"}


def _main():
    for line in iter(_requests.readline, ""):
        try:
            request = json.loads(line)
        except Exception:
            continue
        op, reply = request.get("op"), {"id": request.get("id")}
        if op == "inspect":
            reply["inspect"] = _inspect()
        elif op == "explore":
            try:
                reply["explore"] = _explore(request.get("req", {}))
            except Exception as e:
                reply["explore"] = {"error": str(e)}
        else:
            reply["outputs"] = _run(request.get("code", ""))
        _reply("__PRISM_RESULT__", reply)


_main()
