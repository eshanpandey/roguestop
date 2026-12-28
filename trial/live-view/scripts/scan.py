"""Pattern matching for secrets and likely personal data. It returns kinds and counts, never values."""
import re

def _luhn(s):
    d = [int(c) for c in s if c.isdigit()][::-1]
    return 13 <= len(d) <= 19 and sum(d[0::2]) + sum(sum(divmod(x * 2, 10)) for x in d[1::2]) % 10 == 0

PATTERNS = [
    ("private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)", None),
    ("API key", r"\b(?:sk-[A-Za-z0-9_\-]{16,}|sk_live_[A-Za-z0-9]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|xox[abp]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_\-]{35})", None),
    ("password or token", r"(?i)(?<![\w\-])[\w\-]{0,40}(?:password|passwd|secret|token|api_?key)[\w\-]{0,40}[\"']?\s*[=:]\s*[\"']?[^\s\"',;]{6,}", None),
    ("password in URL", r"\b[a-z][a-z0-9+.\-]{0,20}://[^/\s:@]{1,100}:[^/\s@]{1,200}@", None),
    ("card number", r"\b(?:\d[ \-]?){12,18}\d\b", _luhn),
    ("email", r"(?<![\w.+\-])[\w.+\-]{1,64}@[\w\-]{1,63}(?:\.[\w\-]{1,63}){1,8}", None),
    ("phone", r"(?<![\w.])\+\d{1,3}[ \-]?\d{3,5}[ \-]?\d{4,6}\b|(?<![\w.\-])[6-9]\d{4}[ \-]?\d{5}(?![\w.\-])", None),
    ("Aadhaar-like", r"(?<![\d.\-])[2-9]\d{3} \d{4} \d{4}(?![\d.\-])", None),
    ("PAN-like", r"\b[A-Z]{5}\d{4}[A-Z]\b", None),
    ("US SSN-like", r"\b\d{3}-\d{2}-\d{4}\b", None),
]

def scan(text):
    """Return ({kind: count}, text with every match replaced)."""
    found = {}
    for kind, pattern, check in PATTERNS:
        def sub(m, kind=kind, check=check):
            if check and not check(m.group()):
                return m.group()
            found[kind] = found.get(kind, 0) + 1
            return f"[{kind}]"
        text = re.sub(pattern, sub, text)
    return found, text
