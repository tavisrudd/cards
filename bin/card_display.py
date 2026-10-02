"""Display home-relative paths without changing stored or operational paths."""
from contextlib import contextmanager
from pathlib import Path
import re
import sys


class DisplayStream:
    def __init__(self, stream):
        self.stream = stream
        home = str(Path.home())
        self.pattern = re.compile(r'(?<![\w/~\-])' + re.escape(home) + r'(?=$|[/\s\"\'\]\[},);:])') if home != '/' else None
        self.block = None

    def format(self, text):
        rows = []
        for line in text.splitlines(keepends=True):
            if self.block:
                rows.append(line)
                if re.match(r'^\s*#\+end_' + re.escape(self.block) + r'\s*$', line, re.I):
                    self.block = None
                continue
            begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
            if begin:
                self.block = begin[1]
                rows.append(line)
            else:
                rows.append(self.pattern.sub('~', line) if self.pattern else line)
        return ''.join(rows)

    def write(self, text):
        if not isinstance(text, str):
            raise TypeError("display stream accepts text")
        self.stream.write(self.format(text))
        return len(text)

    def __getattr__(self, name):
        return getattr(self.stream, name)


def display_text(text):
    return DisplayStream(None).format(text)


@contextmanager
def display_streams():
    stdout, stderr = sys.stdout, sys.stderr
    sys.stdout, sys.stderr = DisplayStream(stdout), DisplayStream(stderr)
    try:
        yield
    finally:
        sys.stdout, sys.stderr = stdout, stderr
