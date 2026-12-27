"""Notebook commands (open, execute-cell, execute-all, export, list).

These were planned but never built; earlier versions of this module answered
with made-up results. The ``prismnote`` command does not use it.
"""

import json
import sys

NOT_BUILT = (
    "This command was never built. Start PrismNote with 'prismnote' and use it in the "
    "browser, or run a notebook with 'jupyter nbconvert --to notebook --execute'."
)


def main() -> None:
    print(json.dumps({"status": "error", "message": NOT_BUILT}))
    sys.exit(1)


if __name__ == "__main__":
    main()
