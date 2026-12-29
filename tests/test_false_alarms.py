"""Ordinary file writes that no longer ask, and the look-alikes that still do."""

import os

import pytest

from roguestop.engine import Engine
from roguestop.models import Decision, ToolCall
from roguestop.policy import Policy, load

STOPPED = (Decision.ASK, Decision.BLOCK)


def project(tmp_path, monkeypatch):
    home = tmp_path / "home"
    (home / "proj").mkdir(parents=True, exist_ok=True)
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("USERPROFILE", str(home))
    return str(home / "proj")


def write(cwd, path, content, tool="Write", policy=None):
    call = ToolCall(tool, {"file_path": os.path.join(cwd, path), "content": content}, cwd=cwd)
    return Engine(policy or load(search_from=cwd)).evaluate(call).decision


@pytest.mark.parametrize("path", ["README.md", "docs/deploy.rst", "notes/release.adoc", "docs/production.md"])
def test_a_document_may_mention_production(tmp_path, monkeypatch, path):
    assert write(project(tmp_path, monkeypatch), path, "Deploy to production on Friday.") not in STOPPED


@pytest.mark.parametrize("path", [
    "deploy.sh", "config/prod.env", "docs/page.mdx", "public/index.html", "vercel.json",
    "CLAUDE.md", "AGENTS.md", "pkg/SKILL.md", ".claude/commands/ship.md", ".github/copilot-instructions.md",
    "README.md:run.sh",
])
def test_other_files_that_mention_production_still_ask(tmp_path, monkeypatch, path):
    assert write(project(tmp_path, monkeypatch), path, "Deploy to production on Friday.") in STOPPED


@pytest.mark.skipif(os.name == "nt", reason="making a symlink needs a special right on Windows")
def test_a_document_name_that_links_to_a_script_still_asks(tmp_path, monkeypatch):
    cwd = project(tmp_path, monkeypatch)
    os.symlink(os.path.join(cwd, "deploy.sh"), os.path.join(cwd, "notes.md"))
    assert write(cwd, "notes.md", "ssh production ./wipe") in STOPPED


def test_a_code_freeze_covers_documents(tmp_path, monkeypatch):
    policy = Policy(change_freeze=True, production_markers=["production"])
    assert write(project(tmp_path, monkeypatch), "README.md", "production", policy=policy) in STOPPED


FONTS = "https://fonts.googleapis.com/css2?family=Inter:wght@300;400;500;600;700;800&family=JetBrains+Mono:wght@400&display=swap"


def test_a_google_fonts_link_in_a_page_runs(tmp_path, monkeypatch):
    assert write(project(tmp_path, monkeypatch), "index.html", f'<link href="{FONTS}">') not in STOPPED


@pytest.mark.parametrize("url", [
    FONTS.replace("fonts.googleapis.com", "fonts.googleapis.com.evil.io"),
    FONTS.replace("fonts.googleapis.com", "fonts.googleapis.com@evil.io"),
    FONTS.replace("https://fonts.googleapis.com", "https://evil.io"),
    FONTS.replace("/css2", "/upload"),
    FONTS.replace("https:", "http:"),
])
def test_look_alike_links_still_ask(tmp_path, monkeypatch, url):
    assert write(project(tmp_path, monkeypatch), "index.html", f'<link href="{url}">') in STOPPED
