# How cells run

- **Each notebook has its own Python process**, started at its first run. It keeps
  running until you restart it or stop PrismNote. If it crashes, the next run
  starts a new one, without the old variables.
- **SQL cells** become Python that calls the database's package, in the same
  process. The password is looked up when the cell runs and is not written into
  the notebook.
- **Other languages** are written to a temporary file and run by the program
  installed on your computer. See [Languages](./MULTI_LANGUAGE_SUPPORT.md).
- **Stop** interrupts the running cell. Variables are kept.
- **There is no time limit** unless PrismNote is started with
  `PRISMNOTE_CELL_TIMEOUT` set to a number of seconds.
- **`input()` does not work.** Use `prism.input(name)`, which shows a field in the
  output.

Cells run with your own permissions and are not sandboxed.

## Docker sandbox (API only)

`POST /api/docker/sandbox/execute` runs Python, shell, JavaScript or Ruby in a
throwaway container without network access and with memory, processor and time
limits. It needs Docker. Notebook cells do not use it.

## Scheduled jobs

A job runs a notebook's cells in order in the same way. Jobs run only while
PrismNote is running.
