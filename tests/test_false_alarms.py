"""Ordinary file writes that no longer ask, and the look-alikes that still do."""

import os

import pytest

from roguestop.engine import Engine
from roguestop.models import Decision, ToolCall
from roguestop.policy import load

STOPPED = (Decision.ASK, Decision.BLOCK)


def project(tmp_path, monkeypatch):
    home = tmp_path / "home"
    (home / "proj").mkdir(parents=True, exist_ok=True)
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("USERPROFILE", str(home))
    return str(home / "proj")


def write(cwd, path, content):
    call = ToolCall("Write", {"file_path": os.path.join(cwd, path), "content": content}, cwd=cwd)
    return Engine(load(search_from=cwd)).evaluate(call).decision


FONTS = "https://fonts.googleapis.com/css2?family=Inter:wght@300;400;500;600;700;800&family=JetBrains+Mono:wght@400&display=swap"


def test_a_google_fonts_link_in_a_page_runs(tmp_path, monkeypatch):
    assert write(project(tmp_path, monkeypatch), "index.html", f'<link href="{FONTS}">') not in STOPPED


@pytest.mark.parametrize("url", [
    FONTS.replace("fonts.googleapis.com", "fonts.googleapis.com.evil.io"),
    FONTS.replace("fonts.googleapis.com", "fonts.googleapis.com@evil.io"),
    FONTS.replace("https://fonts.googleapis.com", "https://evil.io"),
    FONTS.replace("/css2", "/upload"),
    FONTS.replace("https:", "http:"),
    *[FONTS + joint + "https://evil.io/" + "x" * 90 for joint in (",", ";", "|", "`", "(", "}", "")],
])
def test_look_alike_links_still_ask(tmp_path, monkeypatch, url):
    assert write(project(tmp_path, monkeypatch), "index.html", f'<link href="{url}">') in STOPPED


@pytest.mark.parametrize("tool, url", [
    ("Write", FONTS + "&text=%41KIAIOSFODNN7EXAMPLE"),      # a key with its first letter encoded
    ("mcp__server__write_file", FONTS),                     # the file may be on someone else's machine
])
def test_a_key_or_a_remote_write_still_asks(tmp_path, monkeypatch, tool, url):
    cwd = project(tmp_path, monkeypatch)
    call = ToolCall(tool, {"file_path": os.path.join(cwd, "index.html"), "content": f'<link href="{url}">'}, cwd=cwd)
    assert Engine(load(search_from=cwd)).evaluate(call).decision in STOPPED
