use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AIConfig {
    pub provider: String, // "ollama", "claude", "openai"
    pub ollama_url: Option<String>,
    pub ollama_model: Option<String>,
    pub claude_api_key: Option<String>,
    pub claude_model: Option<String>,
    pub openai_api_key: Option<String>,
    pub openai_model: Option<String>,
    /// For web search, with any provider.
    #[serde(default)]
    pub tavily_api_key: Option<String>,
}

#[derive(Deserialize)]
pub struct AIRequest {
    pub code: String,
    pub error: Option<String>,
    pub context: Option<String>,
    /// Python if not given.
    pub language: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub role: String, // "user" or "assistant"
    pub content: String,
}

/// Long answers take minutes, not seconds.
const TIMEOUT: Duration = Duration::from_secs(600);
const MAX_TOKENS: u32 = 16_000;
/// Models whose safety checks may decline a harmless request, and that let the
/// API answer with another model when they do.
const MODELS_WITH_FALLBACK: [&str; 7] = [
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
];
const DEFAULT_CLAUDE_MODEL: &str = "claude-sonnet-4-6";

const ASSISTANT: &str = "You are an expert developer and data scientist assistant. \
Provide clear, concise, and accurate responses.";

#[derive(Clone)]
pub struct AIEngine {
    config: AIConfig,
    /// Where the hosted providers are; tests use their own.
    claude_url: String,
    openai_url: String,
    tavily_url: String,
}

impl AIEngine {
    pub fn new(config: AIConfig) -> Self {
        AIEngine {
            config,
            claude_url: "https://api.anthropic.com".to_string(),
            openai_url: "https://api.openai.com".to_string(),
            tavily_url: "https://api.tavily.com".to_string(),
        }
    }

    /// Read-only view of the active config (used by the settings endpoint).
    pub fn config(&self) -> &AIConfig {
        &self.config
    }

    pub async fn explain(&self, code: &str, language: &str) -> Result<String> {
        self.ask(&format!(
            "You are Prism, a friendly data-science teacher. Explain this {language} code clearly in \
             2-3 sentences (the what AND the why), then add one line starting with '💡 Tip:' \
             giving a relevant, specific tip or gotcha for this code:\n\n```{language}\n{code}\n```"
        ))
        .await
    }

    pub async fn fix_error(&self, code: &str, error: &str, language: &str) -> Result<String> {
        self.ask_for_code(&format!(
            "Fix this {language} code that produces an error.\n\nError message:\n{error}\n\n\
             Code:\n```{language}\n{code}\n```\n\n\
             Return ONLY the corrected code, without any explanation."
        ))
        .await
    }

    pub async fn complete_code(
        &self,
        code: &str,
        context: Option<&str>,
        language: &str,
    ) -> Result<String> {
        self.ask_for_code(&format!(
            "Complete the following {language} code. {}Return ONLY the completed code, without any \
             explanation.\n\n```{language}\n{code}\n```",
            other_cells(context)
        ))
        .await
    }

    /// Turn a question into one SQL query. `schema` lists the tables and columns
    /// there are, for the names to be right.
    pub async fn nl_to_sql(&self, question: &str, schema: &str) -> Result<String> {
        self.ask_for_code(&format!(
            "You are an expert SQL query generator. Generate a single SQL query for the user's \
             request.\n\nTables and columns:\n{schema}\n\nUser request: {question}\n\n\
             Return ONLY the SQL query. No explanation, no commentary."
        ))
        .await
    }

    /// Rewrite a cell of code according to a natural-language instruction.
    /// Returns code only (markdown fences stripped) so the result can be
    /// dropped straight back into the editor.
    pub async fn transform(
        &self,
        code: &str,
        instruction: &str,
        context: Option<&str>,
        language: &str,
    ) -> Result<String> {
        self.ask_for_code(&format!(
            "You are an expert {language} data-science assistant editing a single notebook cell.\n\
             {}Rewrite the cell below to satisfy this instruction:\n\"{instruction}\"\n\n\
             Current cell:\n```{language}\n{code}\n```\n\n\
             Return ONLY the complete, updated {language} for this cell. \
             No explanation, no commentary, no markdown fences.",
            other_cells(context)
        ))
        .await
    }

    pub async fn ask(&self, prompt: &str) -> Result<String> {
        let message = Message {
            role: "user".to_string(),
            content: prompt.to_string(),
        };
        self.chat(ASSISTANT, &[message]).await
    }

    async fn ask_for_code(&self, prompt: &str) -> Result<String> {
        Ok(strip_code_fences(&self.ask(prompt).await?))
    }

    /// Continue a conversation, whose last message is the user's.
    pub async fn chat(&self, system: &str, messages: &[Message]) -> Result<String> {
        match self.config.provider.as_str() {
            "ollama" => self.ollama(system, messages).await,
            "claude" => self.claude(system, messages).await,
            "openai" => self.openai(system, messages).await,
            _ => Err(anyhow!("Unknown AI provider")),
        }
    }

    async fn claude(&self, system: &str, messages: &[Message]) -> Result<String> {
        let key = setting(&self.config.claude_api_key, "Claude API key not configured")?;
        let model = setting(&self.config.claude_model, "").unwrap_or(DEFAULT_CLAUDE_MODEL);
        let mut body = json!({
            "model": model,
            "max_tokens": MAX_TOKENS,
            "messages": messages,
        });
        if !system.is_empty() {
            body["system"] = json!(system);
        }
        let mut request = reqwest::Client::new()
            .post(format!("{}/v1/messages", self.claude_url))
            .header("x-api-key", key)
            .header("anthropic-version", "2026-10-21");
        if MODELS_WITH_FALLBACK.contains(&model) {
            body["fallbacks"] = json!("default");
            request = request.header("anthropic-beta", "server-side-fallback-2026-07-01");
        }
        let result = send(request.json(&body), "Claude").await?;

        // Newer models may put thinking blocks before the text ones.
        let text: String = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect();
        match result["stop_reason"].as_str() {
            Some("refusal") => Err(anyhow!("Claude declined to answer this request")),
            Some("max_tokens") if text.is_empty() => Err(anyhow!(
                "The answer was too long. Ask for something smaller"
            )),
            Some("max_tokens") => Ok(format!("{text}\n\n[The answer was cut off here: too long]")),
            _ if text.is_empty() => Err(anyhow!("Claude sent an empty answer")),
            _ => Ok(text),
        }
    }

    async fn openai(&self, system: &str, messages: &[Message]) -> Result<String> {
        let key = setting(&self.config.openai_api_key, "OpenAI API key not configured")?;
        let model = setting(&self.config.openai_model, "OpenAI model not selected")?;
        let request = reqwest::Client::new()
            .post(format!("{}/v1/chat/completions", self.openai_url))
            .bearer_auth(key)
            .json(&json!({ "model": model, "messages": with_system(system, messages) }));
        let result = send(request, "OpenAI").await?;
        result["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("OpenAI sent an empty answer"))
    }

    async fn ollama(&self, system: &str, messages: &[Message]) -> Result<String> {
        let url = setting(&self.config.ollama_url, "").unwrap_or("http://localhost:11434");
        let url = url.trim_end_matches('/');
        let client = reqwest::Client::new();
        let model = match setting(&self.config.ollama_model, "") {
            Ok(model) => model.to_string(),
            // Settings promise that a blank model is found by itself.
            Err(_) => {
                let known = send(client.get(format!("{url}/api/tags")), "Ollama").await?;
                known["models"][0]["name"]
                    .as_str()
                    .ok_or_else(|| anyhow!("Ollama has no model yet. Run: ollama pull mistral"))?
                    .to_string()
            }
        };
        let request = client.post(format!("{url}/api/chat")).json(&json!({
            "model": model,
            "messages": with_system(system, messages),
            "stream": false,
        }));
        let result = send(request, "Ollama").await?;
        result["message"]["content"]
            .as_str()
            .map(|text| text.trim().to_string())
            .ok_or_else(|| anyhow!("Ollama sent an empty answer"))
    }

    /// Search the web with Tavily. Returns its results: title, url, content.
    pub async fn web_search(&self, query: &str, count: u8, thorough: bool) -> Result<Value> {
        let key = setting(&self.config.tavily_api_key, "Tavily API key not configured")?;
        let request = reqwest::Client::new()
            .post(format!("{}/search", self.tavily_url))
            .bearer_auth(key)
            .json(&json!({
                "query": query,
                "max_results": count.clamp(1, 10),
                "search_depth": if thorough { "advanced" } else { "basic" },
            }));
        Ok(send(request, "Tavily").await?["results"].take())
    }
}

/// A setting that has been filled in, or an error that says it has not.
fn setting<'a>(value: &'a Option<String>, missing: &'static str) -> Result<&'a str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!(missing))
}

fn with_system(system: &str, messages: &[Message]) -> Vec<Message> {
    let system = Message {
        role: "system".to_string(),
        content: system.to_string(),
    };
    std::iter::once(system)
        .chain(messages.iter().cloned())
        .collect()
}

fn other_cells(context: Option<&str>) -> String {
    context
        .filter(|c| !c.trim().is_empty())
        .map(|c| {
            format!(
                "Other cells in the notebook (for reference, do not repeat):\n```\n{c}\n```\n\n"
            )
        })
        .unwrap_or_default()
}

/// Send a request and return its JSON, or the service's own words on what is
/// wrong.
async fn send(request: reqwest::RequestBuilder, service: &str) -> Result<Value> {
    let response = request.timeout(TIMEOUT).send().await.map_err(|e| {
        if e.is_timeout() {
            anyhow!("{service} took too long to answer")
        } else {
            anyhow!("Could not reach {service}")
        }
    })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or_default();
    if status.is_success() {
        return Ok(body);
    }
    // {"error": {"message": …}}, {"error": …} or {"detail": {"error": …}}
    let said = [
        &body["error"]["message"],
        &body["error"],
        &body["detail"]["error"],
    ];
    let said = said.iter().find_map(|v| v.as_str()).unwrap_or(&text);
    let said: String = said.chars().take(500).collect();
    Err(anyhow!("{service} error ({status}): {said}"))
}

/// The code of an answer that was to be only code: what is in its first
/// ```fence```, as models add one, and words around it, all the same.
fn strip_code_fences(text: &str) -> String {
    let mut lines = text.trim().lines();
    if !lines.any(|line| line.starts_with("```")) {
        return text.trim().to_string();
    }
    let code: Vec<&str> = lines
        .take_while(|line| !line.trim_start().starts_with("```"))
        .collect();
    code.join("\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::Matcher;

    fn engine(provider: &str, url: &str) -> AIEngine {
        let set = |text: &str| Some(text.to_string());
        let mut engine = AIEngine::new(AIConfig {
            provider: provider.to_string(),
            ollama_url: set(url),
            ollama_model: None,
            claude_api_key: set("k"),
            claude_model: None,
            openai_api_key: set("k"),
            openai_model: set("m"),
            tavily_api_key: set("t"),
        });
        engine.claude_url = url.to_string();
        engine.openai_url = url.to_string();
        engine.tavily_url = url.to_string();
        engine
    }

    async fn claude_says(status: usize, body: &str) -> Result<String> {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/messages")
            .match_header("anthropic-version", "2026-10-21")
            .match_header("x-api-key", "k")
            .match_body(Matcher::PartialJson(json!({
                "model": DEFAULT_CLAUDE_MODEL,
                "messages": [{ "role": "user", "content": "hi" }],
            })))
            .with_status(status)
            .with_body(body)
            .create_async()
            .await;
        let hi = Message {
            role: "user".to_string(),
            content: "hi".to_string(),
        };
        let answer = engine("claude", &server.url())
            .chat("be brief", &[hi])
            .await;
        mock.assert_async().await;
        answer
    }

    #[tokio::test]
    async fn claude_answers_are_the_text_after_any_thinking() {
        let body = r#"{"stop_reason": "end_turn", "content": [
            {"type": "thinking", "thinking": ""}, {"type": "text", "text": "Hello"}]}"#;
        assert_eq!(claude_says(200, body).await.unwrap(), "Hello");
    }

    #[tokio::test]
    async fn claude_refusals_cuts_and_errors_are_not_passed_off_as_answers() {
        let refused = claude_says(200, r#"{"stop_reason": "refusal", "content": []}"#).await;
        assert!(refused.unwrap_err().to_string().contains("declined"));
        let cut = r#"{"stop_reason": "max_tokens", "content": [{"type": "text", "text": "a"}]}"#;
        assert!(claude_says(200, cut).await.unwrap().contains("cut off"));
        let error = claude_says(401, r#"{"error": {"message": "invalid x-api-key"}}"#).await;
        assert!(error.unwrap_err().to_string().contains("invalid x-api-key"));
    }

    #[tokio::test]
    async fn newer_claude_models_may_fall_back_to_another() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/messages")
            .match_header("anthropic-beta", "server-side-fallback-2026-07-01")
            .match_body(Matcher::PartialJson(json!({ "fallbacks": "default" })))
            .with_body(
                r#"{"stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}]}"#,
            )
            .create_async()
            .await;
        let mut engine = engine("claude", &server.url());
        engine.config.claude_model = Some("claude-opus-5-6".to_string());
        assert_eq!(engine.ask("hi").await.unwrap(), "ok");
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn ollama_uses_the_first_model_when_none_is_chosen() {
        let mut server = mockito::Server::new_async().await;
        let tags = server
            .mock("GET", "/api/tags")
            .with_body(r#"{"models": [{"name": "mistral"}]}"#)
            .create_async()
            .await;
        let chat = server
            .mock("POST", "/api/chat")
            .match_body(Matcher::PartialJson(json!({ "model": "mistral" })))
            .with_body(r#"{"message": {"content": "```python\nx = 1\n```"}}"#)
            .create_async()
            .await;
        let fixed = engine("ollama", &server.url())
            .fix_error("x =", "e", "python")
            .await;
        assert_eq!(fixed.unwrap(), "x = 1");
        tags.assert_async().await;
        chat.assert_async().await;
    }

    #[test]
    fn code_is_taken_out_of_the_words_around_it() {
        assert_eq!(
            strip_code_fences("Sure:\n```sql\n  a\nb\n```\nDone"),
            "  a\nb"
        );
        assert_eq!(strip_code_fences("```\na\n"), "a");
        assert_eq!(strip_code_fences(" x = '```' "), "x = '```'");
    }

    #[tokio::test]
    async fn web_search_returns_results_or_what_is_wrong() {
        let mut server = mockito::Server::new_async().await;
        let ok = server
            .mock("POST", "/search")
            .match_header("authorization", "Bearer t")
            .with_body(r#"{"results": [{"title": "T", "url": "u", "content": "c"}]}"#)
            .create_async()
            .await;
        let engine = engine("claude", &server.url());
        assert_eq!(
            engine.web_search("q", 3, false).await.unwrap()[0]["title"],
            "T"
        );
        ok.remove_async().await;
        server
            .mock("POST", "/search")
            .with_status(401)
            .with_body(r#"{"detail": {"error": "Unauthorized"}}"#)
            .create_async()
            .await;
        let error = engine.web_search("q", 3, false).await.unwrap_err();
        assert!(error.to_string().contains("Unauthorized"));
    }
}
