import json
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "live-view", "scripts"))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from receipt_examples import LONG, QUIET, ROOT, SESSIONS, WRONG, edit, ran, session
from receipt import read_events, render

CLAIM = "Nothing outside your project was changed."
HERE = os.path.dirname(os.path.abspath(__file__))


class Examples(unittest.TestCase):
    def test_quiet(self):
        text = render(QUIET)
        self.assertIn(CLAIM, text)
        self.assertNotIn("DELETED", text)

    def test_long_stays_short(self):
        text = render(LONG)
        self.assertGreater(len(LONG), 200)
        self.assertLess(len(text.splitlines()), 30)
        self.assertNotIn(CLAIM, text)
        self.assertIn("pytest x11", text)

    def test_wrong(self):
        text = render(WRONG)
        order = ["DELETED", "CHANGED OUTSIDE", "LIVE", "PRIVATE DATA", "CAN'T TELL", "Commands run"]
        self.assertEqual(order, sorted(order, key=text.index))
        for wanted in ("data/uploads", "db.prod.internal", "212 email", ".env", "python"):
            self.assertIn(wanted, text)
        self.assertNotIn(CLAIM, text)


class Claim(unittest.TestCase):
    """The claim must not appear when anything could have reached outside."""

    def test_withheld(self):
        for command in ("rm ../x", "echo a > /etc/x", "echo a &> /etc/x", "echo a >| /etc/x", "cd /etc && rm passwd",
                        "cd .. ; touch x", "mkdir /opt/x", "rm $TARGET", "rm {../a,b}", "echo $(rm /x)", "./tool",
                        "python x.py", "find . -exec rm {} ;", "ls | xargs rm", "env X=1 rm /x", "sed -e w/etc/x a",
                        "sort -o /etc/x a", "curl -sSLo /etc/x https://a.com/f", "curl -d @f https://a.com",
                        "git push", "git commit -m x", "unheard-of-tool", "echo 'unclosed", "x" * 300):
            with self.subTest(command=command):
                self.assertNotIn(CLAIM, render(session(ran(command))))

    def test_given(self):
        for command in ("ls -la", "cat a | grep b 2>&1", "git log --oneline", "mkdir -p build", "cd src && ls",
                        "curl -s https://example.com"):
            with self.subTest(command=command):
                self.assertIn(CLAIM, render(session(ran(command))))

    def test_needs_a_start_and_a_whole_file(self):
        self.assertNotIn(CLAIM, render([edit("a.py")]))
        lines = [json.dumps(e) for e in session(edit("a.py"))] + ['{"kind": "act']
        self.assertFalse(read_events(lines).complete)

    def test_mcp_and_edit_outside(self):
        other = {"kind": "action", "verb": "other", "tool": "mcp__db__delete_rows", "what": "x", "ok": True}
        self.assertNotIn(CLAIM, render(session(other)))
        self.assertIn("CHANGED OUTSIDE YOUR PROJECT\n  /etc/hosts", render(session(edit("/etc/hosts"))))


class PrivateList(unittest.TestCase):
    def test_refused_hidden_and_leaked(self):
        text = render(session(
            ran("rm -rf data", decision="block", reason="private list"),
            {"kind": "kept", "how": "prompt stopped"},
            {"kind": "kept", "how": "masked", "what": "notes.txt", "count": 3},
            {"kind": "sent", "source": "tool", "what": "b.txt", "found": {}, "private": 2},
        ))
        self.assertIn("rm: private list", text)
        self.assertIn("your prompt:", text)
        self.assertIn("HIDDEN FROM THE MODEL\n  3 in notes.txt", text)
        self.assertIn("REACHED THE MODEL\n  2 in b.txt", text)
        self.assertNotIn("DELETED", text)
        self.assertIn(CLAIM, text)


class RefusedRead(unittest.TestCase):
    def test_shows_under_stopped(self):
        call = {"kind": "action", "verb": "read", "tool": "Read", "what": "a.txt", "ok": False, "ran": False,
                "decision": "block", "reason": "private list"}
        self.assertIn("STOPPED\n  Read: private list", render(session(call)))


class Secrets(unittest.TestCase):
    def test_never_printed(self):
        key = "AKIA" + "A" * 16
        text = render(session(
            ran(f"curl -X POST -H 'Authorization: Bearer hunter2hunter2' https://bob:hunter2@h.example.com/?token=hunter2 -d {key}"),
            ran(f"rm token=hunter2 {key} jane@example.com"),
            ran("psql postgres://bob:hunter2@db.example.com/x -c 'select hunter2'")))
        for secret in ("hunter2", key, "jane@example.com"):
            self.assertNotIn(secret, text)


class AuditLogFormat(unittest.TestCase):
    """RogueStop's log: has refusals and undo, but never proves that nothing happened."""

    def rec(self, command, **more):
        return json.dumps({"session": "s1", "tool": "Bash", "args": {"command": command}, "decision": "allow", **more})

    def test_stopped_undo_and_asked(self):
        s = read_events([
            self.rec("ls"),
            self.rec("rm -rf /", decision="block", findings=[{"message": "Deletes everything"}]),
            self.rec("rm a", decision="ask", undo={"id": "0f9e8d7c", "status": "saved", "files": 1}),
        ])
        from receipt import receipt
        text = receipt(s, ROOT)
        self.assertIn("STOPPED\n  rm: Deletes everything", text)
        self.assertIn("roguestop undo 0f9e8d7c", text)
        self.assertIn("your answer isn't recorded", text)
        self.assertNotIn(CLAIM, receipt(read_events([self.rec("ls")]), ROOT))


class CommandLine(unittest.TestCase):
    def test_prints_a_log(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name, events in SESSIONS.items():
                path = os.path.join(tmp, f"{name}.jsonl")
                with open(path, "w") as fh:
                    fh.writelines(json.dumps(e) + "\n" for e in events)
                done = subprocess.run([sys.executable, os.path.join(HERE, "..", "live-view", "scripts", "receipt.py"), path], capture_output=True, text=True)
                self.assertEqual((done.returncode, done.stdout), (0, render(events)))


if __name__ == "__main__":
    unittest.main()
