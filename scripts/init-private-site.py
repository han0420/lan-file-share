"""Create a single-owner login verifier for lan-file-share private."""

import argparse
import getpass
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import warnings


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", help="Public HTTPS hostname without scheme, port or path")
    parser.add_argument("--username", default="owner")
    parser.add_argument("--output", type=Path, default=Path("site.json"))
    args = parser.parse_args()
    host = args.host.lower()
    labels = host.split(".")
    if len(host) > 253 or len(labels) < 2 or not all(
        re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
        for label in labels
    ):
        parser.error("Enter a hostname such as files.example.org")
    if not re.fullmatch(r"[A-Za-z0-9_.-]{1,100}", args.username):
        parser.error("Use 1–100 letters, digits, periods, hyphens or underscores for the username")
    if args.output.exists():
        parser.error("Config already exists. Choose a new file with --output")
    # Refuse to echo credentials on terminals lacking a secure prompt.
    warnings.simplefilter("error", getpass.GetPassWarning)
    try:
        password = getpass.getpass("New site password: ")
        if len(password) < 16 or len(password.encode()) > 512:
            parser.error("Use at least 16 characters and at most 512 UTF-8 bytes")
        if password != getpass.getpass("Confirm password: "):
            parser.error("Passwords differ")
    except (EOFError, getpass.GetPassWarning):
        parser.error("Run this command in an interactive terminal with password masking")
    salt = secrets.token_bytes(16)
    verifier = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, 600_000, dklen=32)
    config = dict(host=host, username=args.username, salt=salt.hex(), password_hash=verifier.hex())
    fd = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as file:
        json.dump(config, file, indent=2)
        file.write("\n")
    print(f"Created {args.output} for https://{host}/auth/login")


if __name__ == "__main__":
    main()
