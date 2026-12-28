"""Release-gate guard ensuring lockstep version alignment and env-var doc parity across v3.0.0."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

import knowgraph_app

ROOT = Path(__file__).resolve().parents[1]


def test_project_versions_aligned() -> None:
    py_ver = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
    ws_ver = tomllib.loads((ROOT / "rust/Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    core_pkg = tomllib.loads((ROOT / "rust/knowgraph-core/Cargo.toml").read_text(encoding="utf-8"))["package"]
    rs_pkg = tomllib.loads((ROOT / "rust/knowgraph-rs/Cargo.toml").read_text(encoding="utf-8"))["package"]

    assert knowgraph_app.__version__ == py_ver == ws_ver
    assert knowgraph_app.COMPILER_VERSION == py_ver
    assert core_pkg["version"] == {"workspace": True}
    assert rs_pkg["version"] == {"workspace": True}

    for path in (ROOT / "docker-compose.yml", ROOT / "deploy/cloud-run.yaml"):
        assert f"knowgraph-app:{py_ver}" in path.read_text(encoding="utf-8"), f"Version drift in {path}"
    assert not re.search(r"\bv2\.0\b", (ROOT / ".env.example").read_text(encoding="utf-8"))
    assert not re.search(r"\bv2\.0\b", (ROOT / "scripts/run-wsl.sh").read_text(encoding="utf-8"))
    assert not re.search(r"\bv2\.0\b", (ROOT / "scripts/run-windows.ps1").read_text(encoding="utf-8"))


def test_env_vars_synced_in_env_example_and_readme() -> None:
    env_pattern = re.compile(r'"((?:KNOWGRAPH|UPSTASH)_[A-Z0-9_]+)"')
    code_files = [
        ROOT / "rust/knowgraph-rs/src/config.rs",
        ROOT / "rust/knowgraph-rs/src/auth/session.rs",
        ROOT / "rust/knowgraph-rs/src/api/routes.rs",
        ROOT / "rust/knowgraph-rs/src/main.rs",
        ROOT / "src/knowgraph_app/config.py",
    ]
    declared: set[str] = set()
    for cf in code_files:
        declared.update(env_pattern.findall(cf.read_text(encoding="utf-8")))

    env_example = (ROOT / ".env.example").read_text(encoding="utf-8")
    readme = (ROOT / "README.md").read_text(encoding="utf-8")

    missing_env = sorted(v for v in declared if v not in env_example)
    missing_readme = sorted(v for v in declared if v not in readme)
    assert not missing_env, f"Env vars missing from .env.example: {missing_env}"
    assert not missing_readme, f"Env vars missing from README.md: {missing_readme}"
