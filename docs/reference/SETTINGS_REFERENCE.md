# Settings

## In the app (⌘,)

| Setting | Default | Kept in |
|---|---|---|
| Theme, code size, panels | Dark, 14 | This browser |
| Default cell language | Python | This browser |
| Long output: characters shown at first | 10,000 | This browser |
| Auto-save | Off | This browser |
| Web search results and depth | 5, basic | This browser |
| AI provider, models and keys | None | `~/.prismnote/ai_config.json` |
| Accounts (administrators, when sign-in is on) | | `~/.prismnote/prismnote.db` |

API keys are stored as plain text in a file only your account can read. The app
never shows a saved key again. Only an administrator can change the AI provider.

## Environment variables

Set these before starting PrismNote. It does not read a `.env` file by itself.
[`.env.example`](../../.env.example) has the same list to copy.

| Variable | Meaning |
|---|---|
| `PRISMNOTE_PORT` | Port, default 8000. `--port` does the same |
| `PRISMNOTE_DIR` | Folder for notebooks, default `~/.prismnote/notebooks` |
| `PRISMNOTE_CELL_TIMEOUT` | Stop a cell after this many seconds. No limit by default |
| `PRISMNOTE_REQUIRE_LOGIN` | `1` makes people sign in. The first account is the administrator |
| `GOOGLE_CLIENT_ID` | Adds Google sign-in |
| `JWT_SECRET` | Signs sessions. By default a random one is made and kept |
| `PRISMNOTE_AI_PROVIDER` | `claude`, `openai` or `ollama`. Replaces what Settings saved |
| `ANTHROPIC_API_KEY`, `PRISMNOTE_CLAUDE_MODEL` | For Claude |
| `OPENAI_API_KEY`, `PRISMNOTE_OPENAI_MODEL` | For OpenAI |
| `PRISMNOTE_OLLAMA_URL`, `PRISMNOTE_OLLAMA_MODEL` | For Ollama |
| `TAVILY_API_KEY` | Web search in the AI tab |
| `PRISMNOTE_DBT_PROJECT`, `DBT_PROFILES_DIR` | The dbt project for `/api/notebooks/:id/dbt/…` |
| `AIRFLOW_URL`, and `AIRFLOW_TOKEN` or `AIRFLOW_USER` and `AIRFLOW_PASSWORD` | The Airflow server for `/api/airflow/…` |
| `RILL_URL` | A running Rill, default `http://localhost:9009` |
| `RUNPOD_API_KEY` | Lists RunPod machines |

The AI keys above are used only together with `PRISMNOTE_AI_PROVIDER`.

## Ollama and the browser

The AI tab and code suggestions call Ollama from the browser. If Ollama refuses,
start it with PrismNote's address allowed:

```bash
OLLAMA_ORIGINS=http://localhost:8000 ollama serve
```
