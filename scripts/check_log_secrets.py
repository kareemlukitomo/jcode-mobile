#!/usr/bin/env python3
"""Fail when a log call formats a URL, token, code or another secret.

The phone's own log is unreadable on the test device, so this check is the
proof that no secret reaches a log call. Run it from the repository root:

    python3 scripts/check_log_secrets.py
    python3 scripts/check_log_secrets.py --self-test
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# Names that must never be interpolated into a log line.
SECRET_WORDS = (
    "url",
    "uri",
    "token",
    "code",
    "secret",
    "password",
    "passwd",
    "otp",
    "credential",
    "pair",
)

RUST_CALL = re.compile(
    r"(?:log::(?:info|warn|error|debug)!|println!|eprintln!|print!|dbg!)\s*\(",
)
RUST_INTERPOLATION = re.compile(r"\{([^{}]*)\}")
JAVA_CALL = re.compile(r"\bLog\.[dievw]\s*\(")
JAVA_STRING = re.compile(r'"(\\.|[^"\\])*"')
JAVA_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")

# Windows longer than this are only a logging macro that never closed.
MAX_CALL = 2000


def secret_in(text: str) -> str | None:
    """Return the first secret-looking name in an expression, if any."""
    for word in JAVA_IDENT.findall(text):
        lower = word.lower()
        if any(part in lower for part in SECRET_WORDS):
            return word
    return None


def rust_call_text(source: str, start: int) -> str:
    """The argument text of a macro call that opens at `start`."""
    end = source.find(");", start, start + MAX_CALL)
    return source[start : end if end != -1 else start + MAX_CALL]


def check_rust(path: Path, source: str) -> list[str]:
    problems: list[str] = []
    for call in RUST_CALL.finditer(source):
        text = rust_call_text(source, call.start())
        for interpolation in RUST_INTERPOLATION.finditer(text):
            name = secret_in(interpolation.group(1))
            if name is None:
                continue
            line = source.count("\n", 0, call.start()) + 1
            problems.append(f"{path}:{line}: log formats {name}")
    return problems


def check_java(path: Path, source: str) -> list[str]:
    problems: list[str] = []
    for call in JAVA_CALL.finditer(source):
        text = rust_call_text(source, call.start())
        # Message literals are safe; only the values beside them can leak.
        name = secret_in(JAVA_STRING.sub(" ", text))
        if name is None:
            continue
        line = source.count("\n", 0, call.start()) + 1
        problems.append(f"{path}:{line}: log formats {name}")
    return problems


def scan(root: Path) -> list[str]:
    problems: list[str] = []
    for path in sorted(root.glob("src/**/*.rs")) + sorted(root.glob("crates/**/*.rs")):
        if path.name.endswith("_tests.rs"):
            continue
        problems.extend(check_rust(path.relative_to(root), path.read_text(errors="replace")))
    for path in sorted(root.glob("android/**/*.java")):
        problems.extend(check_java(path.relative_to(root), path.read_text(errors="replace")))
    return problems


SELF_TEST_RUST = """fn demo(url: &str, token: String) {
    log::warn!("deep link: ignored {url}");
    log::info!("push: live token register failed: {e}");
    println!("{token}");
}
"""
SELF_TEST_JAVA = """class Demo {
    void f(String url, Exception e) {
        Log.w("jcode", "Pairing QR camera failed: " + e.getClass().getSimpleName());
        Log.i("jcode", "opened " + url);
    }
}
"""


def self_test() -> int:
    rust = check_rust(Path("demo.rs"), SELF_TEST_RUST)
    java = check_java(Path("Demo.java"), SELF_TEST_JAVA)
    if rust != ["demo.rs:2: log formats url", "demo.rs:4: log formats token"]:
        print("self test failed", rust, file=sys.stderr)
        return 1
    if java != ["Demo.java:4: log formats url"]:
        print("self test failed", java, file=sys.stderr)
        return 1
    print("log secret check passed")
    return 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        return self_test()
    root = Path(argv[1]) if len(argv) > 1 else Path.cwd()
    problems = scan(root)
    for problem in problems:
        print(problem)
    print(f"{len(problems)} log call(s) format a secret")
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
