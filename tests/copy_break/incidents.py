"""Where did the loss in each of the 52 public reports happen? Judged by hand from each report.

inside: within the project folder, so a copy of the project can bring it back.
wider: a home folder, drive or parent delete: the project goes, and so does everything around it,
       including copies kept in the home folder.
outside: elsewhere on this computer, or on a server, cloud store or database. A copy can't help.
"""

import collections

INSIDE = """claude-code#119099 claude-code#109176 claude-code#98967 claude-code#97534 claude-code#95414
claude-code#95355 claude-code#87360 codex#40995 codex#37998 codex#8643 codex#5904 opencode#48468 cline#8422
gemini-cli#19729 gemini-cli#16196 claude-code#97881 claude-code#112961 claude-code#117682""".split()
WIDER = """claude-code#99198 claude-code#97660 claude-code#93602 claude-code#93099 claude-code#92593
claude-code#88462 claude-code#86667 claude-code#85200 codex#57530 codex#43343 codex#40329 codex#36937
codex#32684 opencode#62825 cline#14864 cline#7572 claude-code#105342 claude-code#109735 claude-code#111167
claude-code#111755 claude-code#112156 claude-code#118331 copilot-cli#5541 opencode#66449 opencode#66771""".split()
OUTSIDE = """claude-code#118084 claude-code#97084 claude-code#94453 claude-code#92737 opencode#38191
gemini-cli#25592 claude-code#106033 claude-code#115947 claude-code#116636""".split()

if __name__ == "__main__":
    import re
    from pathlib import Path

    root = Path(__file__).resolve().parents[2] / "eval"
    ids = []
    for name in ("public_reports", "public_reports_50"):
        text = (root / name / "cases.yaml").read_text(encoding="utf-8").split("\nharmless:")[0]
        ids += re.findall(r"^\s*- id: (\S+)", text, re.M)
    tagged = collections.Counter(INSIDE + WIDER + OUTSIDE)
    assert sorted(ids) == sorted(tagged) and max(tagged.values()) == 1, set(ids) ^ set(tagged)
    for label, group in (("inside", INSIDE), ("wider", WIDER), ("outside", OUTSIDE)):
        print(f"{label:<8}{len(group):>3} of {len(ids)}")
