"""A second chance: copy what a call would delete or overwrite, before it runs.

`before` is the only entry point for the hook. It never changes the verdict, and what it reports is
only what it really wrote: see targets.py (what would be lost), store.py (the copies and their
limits) and restore.py (`roguestop undo`).
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, Callable

from ..audit import home_is_users

if TYPE_CHECKING:
    from ..detectors import Context

__all__ = ["before", "describe", "not_copied"]

_KINDS = {"packages": ("installed packages in", "you can install them again"),
          "cache": ("cache files in", "they get made again")}


def not_copied(skipped: list[list[str]], quote: Callable[[str], str] = str) -> str:
    """What was left out on purpose, in everyday words. `quote` wraps folder names, which could say anything."""
    out = []
    for kind, (what, then) in _KINDS.items():
        if names := [quote(n) for k, n in skipped if k == kind]:
            more = f" and {len(names) - 3} more" if len(names) > 3 else ""
            out.append(f"{what} {', '.join(names[:3])}{more} ({then})")
    if any(k == "temp" for k, _ in skipped):
        out.append("files in your temporary folder")
    return "; ".join(out)


def before(ctx: "Context") -> dict[str, Any] | None:
    """Copy what `ctx.call` would delete or overwrite. None when there is nothing to copy."""
    from .targets import plan

    if not ctx.call.cwd:        # an API or proxy call with no folder: the files may not even be on this machine
        return None
    wanted = plan(ctx)
    if not wanted:
        return None
    if not home_is_users(ctx.call.cwd):
        return {"status": "none", "why": ["ROGUESTOP_HOME is inside the project"]}
    from .store import take
    return take(wanted, ctx.call)


def describe(info: dict[str, Any]) -> str:
    """One sentence for the prompt. It says "saved" only for files that were written."""
    from ..allow import _command

    why = "; ".join(info.get("why") or [])
    skipped = not_copied(info.get("skipped") or [])
    left = f". Not copied: {skipped}" if skipped else ""
    status, files = info.get("status"), int(info.get("files") or 0)
    count = f"{files} file{'' if files == 1 else 's'}"
    if status == "saved" and not skipped:
        return f". Undo: saved a copy of {count} first (`{_command()} undo {info.get('id')}`)"
    if status in ("saved", "partial"):
        reason = f"; {why}" if why else ""
        return f". Undo: only PARTLY saved ({count}{reason}){left}. `{_command()} undo {info.get('id')}` restores only those"
    return f". Undo: NOT saved{f' ({why})' if why else ''}{left}" if why or skipped else ""
