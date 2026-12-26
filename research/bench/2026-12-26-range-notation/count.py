"""Count the notations that models write for lines of a file.

Usage: uv run --no-project --with pyarrow python -I count.py EXTRACT_PY DATA_DIR
       python -I count.py --check
Reads the public sessions of the tool-token study with the readers of its
extract.py. It counts only text that a model wrote: its prose and its calls.
Tool output is left out. Prints JSON.
"""
import collections
import glob
import importlib.util
import json
import re
import sys
from concurrent.futures import ProcessPoolExecutor

# A path with an extension, as in src/lib.rs. No URL, no host:port.
PATH = r"(?<![\w/:.@-])(?:[\w.-]+/)*[\w-][\w.-]*\.(?:py|pyi|rs|go|js|jsx|ts|tsx|java|kt|c|h|cc|cpp|hpp|rb|php|ex|exs|erl|hs|ml|scala|swift|zig|lua|jl|dart|cs|clj|md|toml|json|ya?ml|cfg|ini|txt|sh|html|css|vue|sql)"
DASH = "[-" + chr(0x2013) + "]"
PROSE = {
    "a.rs:40": re.compile(PATH + r":\d+" + r"(?!\d|" + DASH + r"\d|,\s?\d|\.\.|:\d)"),
    "a.rs:40:7": re.compile(PATH + r":\d+:\d+"),
    "a.rs:40-80": re.compile(PATH + r":\d+" + DASH + r"\d+(?!\d|,\s?\d)"),
    "a.rs:40-80,90-99": re.compile(PATH + r":\d+" + DASH + r"\d+(?:,\s?\d+" + DASH + r"\d+)+"),
    "a.rs:40,80": re.compile(PATH + r":\d+,\s?\d+(?!\d|" + DASH + r"\d)"),
    "a.rs:40..80": re.compile(PATH + r":\d+\.\.=?\d+"),
    "a.rs:L40-L80": re.compile(PATH + r":L\d+(?:" + DASH + r"L?\d+)?"),
    "a.rs#L40-L80": re.compile(PATH + r"#L\d+(?:" + DASH + r"L?\d+)?"),
    "a.rs 40..80": re.compile(PATH + r"`?\s+\d+\.\.\d+"),
    "a.rs 40-80": re.compile(PATH + r"`?\s+\d+" + DASH + r"\d+\b"),
    "a.rs lines 40-80": re.compile(PATH + r"`?,?\s+\(?(?:at |on |around )?lines?\s+~?\d+(?:\s?" + DASH + r"\s?\d+)?", re.I),
    "lines 40-80": re.compile(r"\blines?\s+~?\d+\s?" + DASH + r"\s?\d+", re.I),
    "lines 40..80": re.compile(r"\blines?\s+\d+\.\.\d+", re.I),
    "a.py::name": re.compile(PATH + r"::\w+"),
}
CALLS = {
    "sed -n 40,80p": re.compile(r"\bsed\s+-n\s+(?:-e\s+)?['\"]?\d+,\d+\s?p"),
    "sed -n 1,9p;40,80p": re.compile(r"\bsed\s+-n\s+(?:-e\s+)?['\"]?\d+,\d+\s?p['\"]?(?:\s*;\s*|\s+-e\s+['\"]?)\d+,\d+\s?p"),
    "head | tail": re.compile(r"\bhead\s+-n?\s?\d+[^|;&\n]*\|\s*tail\s+-n?\s?\d+"),
    "awk NR>=40": re.compile(r"\bawk\b[^|;\n]*\bNR\s?[>=<]"),
    "bat -r 40:80": re.compile(r"\bbat\b[^|;\n]*(?:-r|--line-range)[= ]?\d+:\d+"),
    "git -L 40,80": re.compile(r"\bgit\b[^|;\n]*\s-L\s?\d+,"),
    "offset and limit": re.compile(r'"offset":\s?"?\d+'),
    "a.rs:40-80 in a call": re.compile(PATH + r":\d+" + DASH + r"\d+"),
    "a.py::name in a call": re.compile(PATH + r"::\w+"),
}


def count_session(info, events):
    found = collections.Counter()
    for event in events:
        if event[0] == "say":
            for name, pattern in PROSE.items():
                found["prose", name] += len(pattern.findall(event[1]))
        elif event[0] == "call":
            given = event[3]
            command = given.get("command") if isinstance(given, dict) else None
            text = command if isinstance(command, str) else json.dumps(given, ensure_ascii=False)
            for name, pattern in CALLS.items():
                found["call", name] += len(pattern.findall(text))
    return {key: number for key, number in found.items() if number}


def load(extract_py):
    spec = importlib.util.spec_from_file_location("extract", extract_py)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def work(job):
    extract_py, path = job
    module = load(extract_py)
    reader = module.read_nebius if path.endswith(".parquet") else module.read_pi
    rows = []
    for info, events in reader(path):
        rows.append((info["config"], info["model"], count_session(info, events)))
    return rows


def median(values):
    values = sorted(values)
    middle = len(values) // 2
    return values[middle] if len(values) % 2 else (values[middle - 1] + values[middle]) / 2


def main(extract_py, base):
    files = glob.glob(base + "/leaderboard/*.parquet") + glob.glob(base + "/longtail/*.parquet") + glob.glob(base + "/pi/**/*.jsonl", recursive=True)
    sessions, uses, having = collections.Counter(), collections.Counter(), collections.Counter()
    with ProcessPoolExecutor() as pool:
        for rows in pool.map(work, [(extract_py, path) for path in files], chunksize=4):
            for config, _, found in rows:
                sessions[config] += 1
                for key, number in found.items():
                    uses[config, key] += number
                    having[config, key] += 1
    big = [config for config, number in sessions.items() if number >= 100]
    table = []
    for key in [("prose", name) for name in PROSE] + [("call", name) for name in CALLS]:
        shares = [having[config, key] / sessions[config] for config in big]
        table.append(dict(where=key[0], notation=key[1], uses=sum(n for (_, k), n in uses.items() if k == key),
                          sessions=sum(n for (_, k), n in having.items() if k == key), configs=sum(share > 0 for share in shares),
                          median_share=round(median(shares), 4), top_share=round(max(shares), 4), top=max(big, key=lambda c: having[c, key] / sessions[c])))
    by_config = {config: {name: round(having[config, ("prose", name)] / sessions[config], 3) for name in PROSE if having[config, ("prose", name)]} for config in big}
    print(json.dumps(dict(sessions=sum(sessions.values()), configs=len(big), table=table, by_config=by_config), indent=1))


def check():
    cases = {
        "see src/a.rs:40 for it": {"a.rs:40"}, "see src/a.rs:40-80.": {"a.rs:40-80"}, "a.rs:1-9,40-80": {"a.rs:40-80,90-99"}, "a.rs:4,8 here": {"a.rs:40,80"},
        "a.rs:4..8": {"a.rs:40..80"}, "a.rs#L4-L8": {"a.rs#L40-L80"}, "a.rs:L4-L8": {"a.rs:L40-L80"}, "a.rs 4..8": {"a.rs 40..80"}, "a.rs 4-8": {"a.rs 40-80"},
        "`a.rs` lines 4-8": {"a.rs lines 40-80", "lines 40-80"}, "a.rs:4:7: error": {"a.rs:40:7"}, "t/a.py::test_x": {"a.py::name"}, "http://a.com:80 1-2": set(), "at 12:40-13": set(),
    }
    for text, want in cases.items():
        got = {name for (_, name) in count_session({}, [("say", text)])}
        assert got == want, (text, got)
    got = count_session({}, [("call", 1, "bash", {"command": "sed -n '1,9p;40,80p' a.rs && sed -n 4,8p b.rs"})])
    assert got == {("call", "sed -n 40,80p"): 2, ("call", "sed -n 1,9p;40,80p"): 1}, got
    print("ok")


if __name__ == "__main__":
    check() if sys.argv[1:] == ["--check"] else main(sys.argv[1], sys.argv[2])
