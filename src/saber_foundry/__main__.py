"""Allow ``python -m saber_foundry``."""

from .cli import main

if __name__ == "__main__":
    raise SystemExit(main())
