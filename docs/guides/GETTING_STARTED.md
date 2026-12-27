# Getting started

## Install

```bash
pip install prismnote
prismnote
```

The first run downloads the server for your computer, then opens
http://localhost:8000. The [README](../../README.md#installation) lists the
supported systems and how to build from source.

Cells run in the Python that is first on your `PATH`, so install your packages
there (`pip install pandas matplotlib`), or run `!pip install pandas` in a cell.

## Your first notebook

1. Press ⌘N (Ctrl+N on Windows and Linux) and give the notebook a name.
2. Type some Python and press Shift+Enter to run the cell:

   ```python
   import pandas as pd
   sales = pd.DataFrame({"region": ["North", "South"], "total": [120, 95]})
   sales
   ```

3. Save with ⌘S. Notebooks are standard `.ipynb` files in
   `~/.prismnote/notebooks`. Open one from elsewhere with ⌘O; it is saved back
   where it came from.

Changes are not saved by themselves unless you turn on auto-save in Settings.

## Query a database

1. Open **Databases** on the left and add a SQLite, DuckDB, PostgreSQL or MySQL
   connection. The Python package for it must be installed:
   `pip install "prismnote[sql]"` has all of them.
2. Set a cell's language to SQL, pick the connection and write a query.

To query pandas DataFrames instead, start a Python cell with a line holding only
`%sql`. This needs `pip install duckdb`:

```sql
%sql
SELECT region, total FROM sales WHERE total > 100
```

## AI help

Open Settings (⌘,), choose Claude, OpenAI or Ollama under **AI Provider**, and
enter a key (Ollama needs none). Then:

- ⌘K in a cell changes its code from a description. In a SQL cell it writes a
  query using the tables of the cell's connection.
- ⌘I opens the assistant for the selected cell: explain, fix, add comments.
- The **AI** tab at the bottom is a chat about the notebook. In Plan mode it only
  answers. In Act mode it suggests changes, each made only if you agree.

## Shortcuts

Press `?` for the full list.

| Keys | Action |
|---|---|
| Shift+Enter | Run the cell |
| ⌘⇧Enter | Run all cells |
| ⌘K | Search, or edit with AI when in a cell |
| ⌘⇧P | Command palette |
| ⌘E | Data explorer |
| ⌘S | Save |

## If something goes wrong

- **"Kernel not available":** Python is missing from `PATH`. Check with
  `python3 --version`.
- **A module is missing:** it is not installed in the Python that PrismNote uses.
  The status bar shows its version; `!pip install <name>` in a cell uses the
  right one.
- **A cell in another language fails to start:** see
  [Languages](./MULTI_LANGUAGE_SUPPORT.md).
