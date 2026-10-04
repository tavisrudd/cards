"""Recorded card activity, independent of its durable lifecycle state."""
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path
import re

from org_edit import Document

STAMP = r'\[\d{4}-\d{2}-\d{2} [^\]\n]+\]'
CLOCK = re.compile(r'^\s*CLOCK:\s*(' + STAMP + r')(?:--(' + STAMP + r'))?(?:\s*=>\s*\d+:\d+)?\s*$')
EVENT = re.compile(r'^\s*- (?:Card state |State |Clock-in\b|Clock-out\b)')


def timestamp(value: str) -> datetime | None:
    match = re.fullmatch(r'\[(\d{4}-\d{2}-\d{2}) \S+ (\d{2}:\d{2})\]', value)
    if not match:
        return None
    try:
        return datetime.strptime(' '.join(match.groups()), '%Y-%m-%d %H:%M')
    except ValueError:
        return None


def creation_date(value: str | None) -> str:
    """Display recorded ADDED dates without fabricating a missing time."""
    if not value:
        return 'unknown'
    recorded = timestamp(value)
    if recorded is not None:
        return recorded.strftime('<%Y-%m-%d %a %H:%M>')
    match = re.fullmatch(r'\[(\d{4}-\d{2}-\d{2}) \S+\]', value)
    if match:
        try:
            return datetime.strptime(match[1], '%Y-%m-%d').strftime('<%Y-%m-%d %a>')
        except ValueError:
            pass
    return 'unknown'


def card_start_time(text: str) -> float | None:
    """First STARTED event in the latest card lifecycle, including closeout."""
    document = Document(text)
    events = []
    for entry in document.entries():
        if entry.title not in ('meta', 'COMMENT meta'):
            continue
        drawer = document.drawer(entry, 'LOGBOOK')
        if drawer is None:
            continue
        for line in document.lines[drawer[0] + 1:drawer[1]]:
            match = re.match(r'^\s*- Card state \S+ → (STARTED|DONE|CANCELLED)\s+(' + STAMP + ')', line)
            if match:
                recorded = timestamp(match[2])
                if recorded is not None:
                    events.append((recorded, match[1]))
    start, closed = None, False
    for recorded, state in sorted(events):
        if state in ('DONE', 'CANCELLED'):
            closed = True
        elif start is None or closed:
            start, closed = recorded.timestamp(), False
    return start


@dataclass(frozen=True)
class Activity:
    clocked_in: bool
    last_work: datetime | None

    def active(self, now: datetime) -> bool:
        return self.clocked_in or (self.last_work is not None
                                  and timedelta(0) <= now - self.last_work <= timedelta(days=1))


def activity(path: Path, text: str | None = None) -> Activity:
    document = Document(path.read_text() if text is None else text)
    times = []
    opened = False
    for entry in document.entries():
        for name in ('CLOCK', 'LOGBOOK'):
            drawer = document.drawer(entry, name)
            if drawer is None:
                continue
            for line in document.lines[drawer[0] + 1:drawer[1]]:
                match = CLOCK.fullmatch(line.rstrip('\r\n'))
                if match:
                    start, end = map(lambda value: timestamp(value) if value else None, match.groups())
                    if start is not None:
                        opened |= match[2] is None
                        times.append(end or start)
                elif name == 'LOGBOOK' and EVENT.match(line):
                    stamps = re.findall(STAMP, line)
                    if stamps:
                        value = timestamp(stamps[-1])
                        if value is not None:
                            times.append(value)
    return Activity(opened, max(times) if times else None)


def inactivity_age(last_work: datetime | None, now: datetime) -> str:
    if last_work is None:
        return 'unknown'
    minutes = max(0, int((now - last_work).total_seconds() // 60))
    days, minutes = divmod(minutes, 1440)
    hours, minutes = divmod(minutes, 60)
    return f'{days}d {hours}h {minutes}m'


def card_activity(path: Path, snapshots=None) -> Activity:
    """Include task-owned reports where finding transitions record work."""
    records = ([activity(source, text) for source, text in snapshots] if snapshots is not None else
               [activity(source) for source in [path, *sorted(path.parent.glob('report--*.org'))]])
    times = [record.last_work for record in records if record.last_work is not None]
    return Activity(any(record.clocked_in for record in records), max(times) if times else None)
