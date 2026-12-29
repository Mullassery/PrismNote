# Languages

Choose a cell's language from the menu at its top left. Python is the default;
Settings can change that for new cells.

| Language | Needs one of these on your `PATH` |
|---|---|
| Python | `python3` |
| SQL | A saved connection |
| JavaScript | `node`, `deno`, `bun` |
| TypeScript | `deno`, `bun`, `tsx`, `node` (22.6 or later) |
| R | `Rscript` |
| Julia | `julia` |
| Go | `go` |
| Rust | `rustc` |
| C++ | `c++`, `g++`, `clang++` |
| Scala | `scala-cli`, `scala` |
| Zig | `zig` |
| Mojo | `mojo` |
| CUDA C++ | `nvcc`, and an NVIDIA graphics card |

PrismNote does not install these. If none is found, the cell says which it needs.

A line at the start of a cell also works: `%sh`, `%md`, `%sql`, `%js`,
`%ruby` and so on.

## What carries over between cells

- **Python:** variables, imports and functions, until the kernel restarts.
- **SQL:** each query is separate, but the database keeps its changes. `%sql`
  cells can read pandas DataFrames.
- **Everything else:** nothing. Each cell is a complete program that starts, runs
  and ends, so Go, Rust and C++ cells need a `main` function. To pass data on,
  write a file and read it in the next cell.

Output is text only. Charts and tables come from Python and SQL cells.

How cells are run is described in [Execution](./EXECUTION_BACKENDS.md).
