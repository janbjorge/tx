"""Turn public agent sessions into one row for each tool call.

Usage: uv run --no-project --with pyarrow,tiktoken python -I extract.py DATA_DIR
       python -I extract.py --check
Reads DATA_DIR/{leaderboard,longtail,pi,commons}. Writes calls.parquet and
sessions.parquet to DATA_DIR.
"""
import ast
import glob
import json
import os
import re
import sys
from concurrent.futures import ProcessPoolExecutor

HEREDOC = re.compile(r"<<-?\s*(['\"]?)([A-Za-z_]\w*)\1([^\n]*)\n(.*?)(?:\n[ \t]*\2[ \t]*(?=\n|$|\))|$)", re.S)
QUOTED = re.compile(r"'[^']*'|\"(?:\\.|[^\"\\])*\"", re.S)
SPLIT = re.compile(r"&&|\|\||;|\n|\|")
LINE_NUMBER = re.compile(r"^(?:[^\s:]+[:\-])?\s*\d+[:\-|\t→]\s?")
WRITES = re.compile(r"\.write\(|write_text|writeFile|File\.write|open\([^)]*['\"][wa]\+?['\"]|fs\.write|\.writelines\(|os\.WriteFile|-i\b.*\bs/")
SCRATCH_PATH = re.compile(r"(^|/)(tmp|scratch)(/|$)|(^|/)(repro|reproduce|debug|test_(fix|bug|issue|repro)|check|verify|demo|probe)[\w.-]*$")

READ = {"cat", "head", "tail", "less", "more", "nl", "bat", "open", "goto", "scroll_up", "scroll_down", "awk", "xxd", "od", "read"}
SEARCH = {"grep", "rg", "ag", "egrep", "fgrep", "search_file", "search_dir", "ack", "zgrep"}
LIST = {"ls", "find", "tree", "wc", "pwd", "file", "stat", "du", "fd", "realpath", "basename", "dirname", "glob"}
EDIT = {"edit", "replace", "patch", "apply_patch", "create", "str_replace", "ed"}
TEST = re.compile(r"\b(pytest|py\.test|tox|nose2?|unittest|jest|vitest|mocha|phpunit|rspec|ctest|nextest|eunit|busted|testthat|ava|karma|playwright)\b|\b(go|cargo|mix|npm|pnpm|yarn|bun|deno|dotnet|swift|zig|lein|sbt|stack|cabal|dune|rebar3|rake|make|mvn|mvnw|gradle|gradlew|flutter|dart|composer|rails|just|bazel|gleam|nx|turbo)\b[^|;&]*\b(test|tests|check-test|surefire|testOnly|spec|runtest)\b|runtests|run_tests|Pkg\.test")
BUILD = re.compile(r"\b(cargo|go|mix|dotnet|swift|zig|sbt|stack|cabal|dune|rebar3|mvn|mvnw|gradle|gradlew|npm|pnpm|yarn|bun|just|bazel|nx|turbo|cmake|ninja)\b[^|;&]*\b(build|check|clippy|vet|compile|compileJava|assemble|package|lint|fmt|format|typecheck|run)\b|^(make|tsc|mypy|ruff|flake8|pylint|black|eslint|prettier|gofmt|rustfmt|rustc|gcc|g\+\+|clang|javac|erlc|ghc|pyright|biome|isort|cmake|ninja|golangci-lint|npx tsc|npx eslint|npx prettier)\b")
SETUP = re.compile(r"^(pip3?|uv|conda|apt|apt-get|brew|npm (i|install|ci)|pnpm (i|install|add)|yarn( install| add)?$|poetry|which|env|printenv|type|command|whereis|export|source|\.|nvm|rustup|go mod|go get|cargo (add|fetch|update)|mix deps|bundle|gem|luarocks|curl|wget|docker|java -version|node -v|python3? (-V|--version)|python3? -m (pip|venv))\b")
SCRIPT = re.compile(r"^(python3?(\.\d+)?|node|ruby|perl|php|deno|bun|tsx|ts-node|npx tsx|elixir|iex|erl|escript|julia|Rscript|lua|luajit|swift|scala|java|go run|cargo run|bash|sh|zsh|\./|/tmp/)")
NOISE = {"cd", "echo", "true", "false", "sleep", "set", "printf", ":", "exit", "wait", "done", "do", "fi", "then", "else", "for", "while", "if", "timeout", "time", "cp", "mkdir", "touch", "chmod", "rm", "mv", "ln", "kill", "pkill", "ps", "unset", "date", "read", "sort", "uniq", "cut", "tr", "xargs", "tee", "column", "jq", "diff", "cmp", "esac", "case", "{", "}", "(", ")", "submit", "ulimit", "trap", "wait"}

FAIL_TEXT = [
    ("edit: text not found", re.compile(r"string to replace not found|could not find|not found in (the )?file|no match(es)? found for|did not match|old_?(string|text).{0,40}not|search text not found|text to replace|Hunk #?\d+ FAILED|patch does not apply|patch failed|AssertionError|ValueError: substring not found|no replacement", re.I)),
    ("edit: text not unique", re.compile(r"not unique|multiple (matches|occurrences)|found \d+ (matches|occurrences)|appears \d+ times|must be unique", re.I)),
    ("edit: stale or unread file", re.compile(r"has not been read yet|modified since read|file has been (modified|changed)", re.I)),
    ("edit: no change", re.compile(r"no changes to make|exactly the same|identical|No changes made", re.I)),
]
FAIL_ANY = [
    ("shell quoting or heredoc", re.compile(r"unexpected EOF|Continuation prompt found|syntax error near|unterminated|unmatched|EOL while scanning|bad substitution|unexpected token", re.I)),
    ("timeout", re.compile(r"shell_command_timeout|timed out|command timeout", re.I)),
    ("path not found", re.compile(r"No such file or directory|cannot access|does not exist|ENOENT|file not found|cannot find the path", re.I)),
    ("command not found", re.compile(r"command not found|not installed|No module named", re.I)),
    ("script syntax error", re.compile(r"SyntaxError|IndentationError")),
    ("too large", re.compile(r"exceeds maximum allowed|too large|maximum allowed tokens", re.I)),
]


def segment_class(text, body):
    words = text.split()
    while words and ("=" in words[0] and not words[0].startswith("-") or words[0] in ("sudo", "time", "nohup", "!", "then", "do", "else")):
        words = words[1:]
    if words and words[0] == "timeout":
        words = [w for w in words[1:]]
        while words and (words[0].startswith("-") or re.fullmatch(r"[\d.]+[smh]?", words[0])):
            words = words[1:]
    if not words:
        return None
    head, line = os.path.basename(words[0]) if not words[0].startswith("./") else words[0], " ".join(words)
    if TEST.search(line):
        return "test"
    if head == "git":
        verb = next((w for w in words[1:] if not w.startswith("-") and not w.startswith("/")), "")
        return {"grep": "search", "apply": "edit", "ls-files": "list", "blame": "read"}.get(verb, "git")
    if head in EDIT:
        return "edit"
    if head == "sed" or head == "perl" and re.search(r"\s-\w*i", line):
        return "edit" if re.search(r"\s(-\w*i\b|-i\S*|--in-place)", line) else "read"
    redirect = re.search(r"(?<![0-9&])>>?\s*([^\s&|;]+)", line)
    if head in ("cat", "tee", "echo", "printf") and (redirect and redirect[1] != "/dev/null" or head == "tee" and body):
        target = redirect[1] if redirect else words[-1]
        return "scratch" if SCRATCH_PATH.search(target) else "edit"
    if head in READ and head != "read":
        return "read"
    if head in SEARCH:
        return "search"
    if head in LIST:
        return "list"
    if SETUP.search(line):
        return "setup"
    if BUILD.search(line):
        return "build"
    if SCRIPT.search(line):
        source = body or line
        return "edit" if WRITES.search(source) and not re.search(r"open\(['\"]/tmp/", source) else "scratch"
    return None if head in NOISE else "other"


def shell_parts(command):
    """Return [(class, characters of the command)] for each step that counts."""
    bodies = []

    def hide(match):
        bodies.append(match[4] or "")
        return f" __BODY{len(bodies) - 1}__ {match[3]}\n"

    quotes = []

    def hide_quote(match):
        quotes.append(match[0])
        return f"__QUOTE{len(quotes) - 1}__"

    text = QUOTED.sub(hide_quote, HEREDOC.sub(hide, command))
    parts, after_pipe = [], False
    position = 0
    for match in list(SPLIT.finditer(text)) + [None]:
        raw = text[position : match.start() if match else len(text)].strip()
        plain = re.sub(r"__QUOTE(\d+)__", lambda m: quotes[int(m[1])], raw)
        body_ids = [int(n) for n in re.findall(r"__BODY(\d+)__", raw)]
        body = "\n".join(bodies[n] for n in body_ids)
        # A quoted -c or -e program is code, not shell words.
        clean = re.sub(r"__BODY\d+__", "", plain).strip()
        first_line = re.sub(r"__QUOTE\d+__", "Q", raw) if re.match(r"\S*(python|node|ruby|perl)\S*\s+-(c|e)\b", raw) else clean
        kind = segment_class(first_line, body or (clean if first_line != clean else ""))
        if kind and not (after_pipe and kind in ("read", "search", "list", "other")):
            parts.append((kind, len(clean) + len(body)))
        elif parts and clean:
            parts[-1] = (parts[-1][0], parts[-1][1] + len(clean) + len(body))
        if match:
            after_pipe = match[0] == "|"
            position = match.end()
    return parts or [("other", len(command))]


TOOLS = {"Read": "read", "read": "read", "Edit": "edit", "MultiEdit": "edit", "edit": "edit", "Write": "edit", "write": "edit", "NotebookEdit": "edit",
         "Grep": "search", "grep": "search", "rg": "search", "Glob": "list", "glob": "list", "find": "list", "ls": "list", "LS": "list", "open": "read", "replace": "edit", "create": "edit",
         "scroll_down": "read", "scroll_up": "read", "goto": "read", "search_file": "search"}


def call_parts(tool, given):
    command = given.get("command") if isinstance(given, dict) else None
    if isinstance(command, str) and tool not in TOOLS:
        return shell_parts(command)
    if isinstance(command, str):
        return [(TOOLS[tool], len(command))]
    size = len(json.dumps(given, ensure_ascii=False))
    if tool.startswith("mcp__") or tool.startswith("mcp"):
        return [("mcp", size)]
    return [(TOOLS.get(tool, "other"), size)]


def edit_way(tool, given):
    """Name the mechanism of an edit."""
    command = given.get("command", "") if isinstance(given, dict) else ""
    if tool in ("Write", "write", "create"):
        return "whole file"
    if not isinstance(command, str) or not command:
        return "line range tool" if isinstance(given, dict) and any("range" in k.lower() for k in given) else "replace tool"
    if tool == "edit" or re.search(r"(^|&&|;|\n)\s*edit\s", command):
        return "line range tool"
    if tool == "replace" or re.search(r"(^|&&|;|\n)\s*replace\s", command):
        return "replace tool"
    if re.search(r"\b(apply_patch|git apply|patch\s+-)", command):
        return "patch"
    if re.search(r"\b(sed|perl)\s[^\n|;]*-\w*i", command):
        return "sed -i"
    if re.search(r"\b(python3?|node|ruby|perl)\b", command):
        return "script"
    return "whole file"


SHELL_ERROR = re.compile(r"^(?:/bin/|/usr/bin/)?(?:ba|z|da)?(?:sh|cat|sed|grep|egrep|ls|head|tail|rg|wc|find|awk|python3?|perl|patch|cp|mv|git|open|edit|replace)\b[^\n]{0,160}?(No such file or directory|cannot access|command not found|not found|syntax error|unexpected EOF|unterminated|unknown command|can't read|can't open file|Invalid regular expression|regex parse error|unmatched|Unmatched)", re.M | re.I)


# The special edit commands of the swelike scaffolds refuse with exit code 0.
REFUSED = [("edit refused: text not in file", "displayed lines (or anywhere in the file)"), ("edit refused: text outside the open window", "Text not found in displayed lines."),
           ("edit refused: linter", "Your proposed edit has introduced new syntax error"), ("edit refused: wrong form", "Please, use the following format in the future"),
           ("edit refused: wrong form", "Error: Invalid line range format"), ("edit refused: text not unique", "Found more than one occurrence")]


def masked_error(kinds, text):
    # A pipe or a semicolon hides the exit code, so read the message too.
    ends = text[:3000] + "\n" + text[-3000:]
    if "edit" in kinds:
        for name, sign in REFUSED:
            if sign in ends:
                return name
    if "edit" in kinds and re.search(r"^(AssertionError|ValueError: substring not found|SyntaxError|IndentationError)|^error: patch|Hunk #\d+ FAILED", ends, re.M):
        return "edit script failed"
    match = SHELL_ERROR.search(ends)
    if not match:
        return None
    return {"no": "path not found", "cannot": "path not found", "can't": "path not found", "command": "command not found", "not": "command not found"}.get(match[1].split()[0].lower(), "shell quoting or pattern")


def failure(kinds, text):
    head = text[-4000:] + text[:4000]
    for name, pattern in (FAIL_TEXT if "edit" in kinds else []) + FAIL_ANY:
        if pattern.search(head):
            return name
    if kinds <= {"search", "list", "git", "read"} and len(text.strip()) < 3:
        return "no match"
    return "test or program failed" if kinds & {"test", "build", "scratch"} else "other exit code"


def key_lines(text):
    for line in text.split("\n"):
        bare = LINE_NUMBER.sub("", line).strip()
        if len(bare) >= 16:
            yield bare


def seen_share(text, *known):
    """Return the share of characters in lines that each set already has."""
    total, hits = 0, [0] * len(known)
    for line in key_lines(text):
        total += len(line)
        for index, lines in enumerate(known):
            if line in lines:
                hits[index] += len(line)
                break
    return [hit / total if total else 0.0 for hit in hits]


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(b.get("text", "") for b in content if isinstance(b, dict))
    return "" if content is None else json.dumps(content, ensure_ascii=False)


# Each reader yields (session fields, events). An event is one of
# ("say", text), ("call", id, tool, input), ("result", id, text, failed),
# ("compact",).

def read_nebius(path):
    import pyarrow.parquet as pq
    source = "leaderboard" if "leaderboard" in path else "longtail"
    for batch in pq.ParquetFile(path).iter_batches(batch_size=20):
        for row in batch.to_pylist():
            if row["scaffold"] not in ("swelike-py", "swelike", "claude-code"):
                continue
            data = json.loads(row["trajectory"])
            use = data["usage"]["tokens"] or {}
            info = dict(source=source, session=row["trajectory_id"], config=row["agent_config_id"], model=row["canonical_model"], scaffold=row["scaffold"],
                        task=row["instance_id"], language=row["programming_language"], resolved=row["resolved"], prompt="\n".join(text_of(p["content"]) for p in data["prompts"]),
                        used_input=use.get("input"), used_cached=use.get("cached_input"), used_output=use.get("output"), used_reasoning=use.get("reasoning"), used_cost=data["usage"].get("cost_usd"))
            yield info, list(nebius_events(data["events"]))


def nebius_events(events):
    for event in events:
        kind = event["type"]
        if kind in ("assistant_message", "assistant_analysis", "final_message"):
            yield "say", text_of(event.get("content"))
        elif kind == "tool_call":
            yield "call", event.get("tool_call_id"), event["tool"], event["input"]
        elif kind == "tool_result":
            text, failed = text_of(event.get("content")), event.get("status") == "error"
            if event.get("error"):
                try:
                    detail = ast.literal_eval(event["error"])
                    text = str(detail.get("output") or detail.get("partial_output") or detail["type"])
                    if "timeout" in detail["type"]:
                        text += "\nshell_command_timeout"
                    if detail["type"] in ("tool_call_not_invoked", "cannot_extract_tool_call_arguments", "multiple_tool_calls_extracted", "unknown_tool") or "tool_call" in detail["type"]:
                        yield "malformed", event.get("tool_call_id"), detail["type"]
                        continue
                except (ValueError, SyntaxError, KeyError, AttributeError):
                    text = str(event["error"])
            yield "result", event.get("tool_call_id"), text, failed


def read_pi(path):
    events, use, model = [], [0, 0, 0, 0.0], None
    for line in open(path, encoding="utf-8", errors="replace"):
        try:
            entry = json.loads(line)
        except ValueError:
            continue
        if entry.get("type") == "compaction":
            events.append(("compact",))
        message = entry.get("message") or {}
        if message.get("role") == "user":
            events.append(("user", text_of(message.get("content"))))
        elif message.get("role") == "assistant":
            model = message.get("model") or model
            spent = message.get("usage") or {}
            use[0] += (spent.get("input") or 0) + (spent.get("cacheRead") or 0) + (spent.get("cacheWrite") or 0)
            use[1] += spent.get("cacheRead") or 0
            use[2] += spent.get("output") or 0
            use[3] += (spent.get("cost") or {}).get("total") or 0
            for block in message.get("content") or []:
                if isinstance(block, dict) and block.get("type") == "text":
                    events.append(("say", block["text"]))
                elif isinstance(block, dict) and block.get("type") == "toolCall":
                    events.append(("call", block.get("id"), block["name"], block.get("arguments") or {}))
        elif message.get("role") == "toolResult":
            events.append(("result", message.get("toolCallId"), text_of(message.get("content")), bool(message.get("isError"))))
    yield dict(source="pi", session=os.path.basename(path), config="pi", model=model or "?", scaffold="pi", task=os.path.basename(path), language="?", resolved=None, prompt="",
               used_input=use[0], used_cached=use[1], used_output=use[2], used_reasoning=None, used_cost=use[3]), events


def read_claude(path):
    events, use, model, counted = [], [0, 0, 0], None, set()
    for line in open(path, encoding="utf-8", errors="replace"):
        try:
            entry = json.loads(line)
        except ValueError:
            continue
        message = entry.get("message")
        if entry.get("isSidechain") or not isinstance(message, dict):
            continue
        if entry.get("isCompactSummary"):
            events.append(("compact",))
        if message.get("role") == "assistant" and message.get("id") not in counted:
            counted.add(message.get("id"))
            model = message.get("model") or model
            spent = message.get("usage") or {}
            use[0] += sum(spent.get(k) or 0 for k in ("input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"))
            use[1] += spent.get("cache_read_input_tokens") or 0
            use[2] += spent.get("output_tokens") or 0
        content = message.get("content")
        for block in content if isinstance(content, list) else [{"type": "text", "text": text_of(content)}]:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "text":
                events.append(("say" if message.get("role") == "assistant" else "user", block.get("text", "")))
            elif block.get("type") == "tool_use":
                events.append(("call", block.get("id"), block["name"], block.get("input") or {}))
            elif block.get("type") == "tool_result":
                events.append(("result", block.get("tool_use_id"), text_of(block.get("content")), bool(block.get("is_error"))))
    yield dict(source="commons", session=os.path.basename(path), config="claude-code", model=model or "?", scaffold="claude-code", task=os.path.basename(path), language="?", resolved=None, prompt="",
               used_input=use[0], used_cached=use[1], used_output=use[2], used_reasoning=None, used_cost=None), events


def measure(info, events, count):
    """Return the session row and the call rows of one session."""
    turn, after_result, calls, rows, order = 0, True, {}, [], []
    shown, written, texts = set(), set(), {"prompt": info.pop("prompt"), "say": "", "user": ""}
    epoch, says = 0, []
    for event in events:
        kind = event[0]
        if kind in ("say", "call", "malformed") and after_result and kind != "malformed":
            turn, after_result = turn + 1, False
        if kind == "compact":
            epoch, shown, written = epoch + 1, set(), set()
        elif kind == "user":
            says.append(("user", turn, epoch, event[1]))
            after_result = True
        elif kind == "say":
            says.append(("say", turn, epoch, event[1]))
        elif kind == "call":
            given = event[3]
            args = given["command"] if isinstance(given, dict) and set(given) == {"command"} and isinstance(given["command"], str) else "\n".join(str(v) for v in given.values()) if isinstance(given, dict) else str(given)
            parts = call_parts(event[2], given if isinstance(given, dict) else {})
            kinds = {p[0] for p in parts}
            row = dict(turn=turn, epoch=epoch, tool=event[2], parts=parts, args=args, result="", failed=False, fail_kind=None, answered=False,
                       way=edit_way(event[2], given if isinstance(given, dict) else {}) if "edit" in kinds else None,
                       retyped=seen_share(args, shown)[0] if "edit" in kinds else 0.0, repeat_shown=0.0, repeat_written=0.0)
            written.update(key_lines(args))
            calls[event[1]] = row
            order.append(row)
        elif kind == "malformed":
            after_result = True
            row = calls.pop(event[1], None)
            if row is None:
                row = dict(turn=turn, epoch=epoch, tool="?", args="", way=None, retyped=0.0, repeat_shown=0.0, repeat_written=0.0)
                order.append(row)
            row.update(parts=[("malformed", 1)], result=event[2], failed=True, fail_kind="malformed call", answered=True)
        elif kind == "result":
            after_result = True
            row = calls.pop(event[1], None)
            if row is None:
                continue
            row["result"], row["failed"], row["answered"] = event[2], event[3], True
            row["masked"] = masked_error({p[0] for p in row["parts"]}, event[2])
            row["repeat_shown"], row["repeat_written"] = seen_share(event[2], shown, written)
            shown.update(key_lines(event[2]))
            if event[3]:
                row["fail_kind"] = failure({p[0] for p in row["parts"]}, event[2])
    last = {}
    for item in order:
        last[item["epoch"]] = max(last.get(item["epoch"], 0), item["turn"])
    for item in says:
        last[item[2]] = max(last.get(item[2], 0), item[1])
    args_tokens = count([r["args"] for r in order])
    result_tokens = count([r["result"] for r in order])
    say_tokens = count([s[3] for s in says])
    prompt_tokens = count([texts["prompt"]])[0]
    added = {}
    for item_turn, item_epoch, tokens in [(r["turn"], r["epoch"], a + b) for r, a, b in zip(order, args_tokens, result_tokens)] + [(s[1], s[2], n) for s, n in zip(says, say_tokens)]:
        added[item_epoch, item_turn] = added.get((item_epoch, item_turn), 0) + tokens
    context, running, seen_epoch = {}, prompt_tokens, 0
    for key in sorted(added):
        if key[0] != seen_epoch:
            running, seen_epoch = prompt_tokens, key[0]
        context[key] = running
        running += added[key]
    for index, row in enumerate(order):
        rows += call_rows(info, index, row, args_tokens[index], result_tokens[index], last[row["epoch"]] - row["turn"], context[row["epoch"], row["turn"]])
    info.update(turns=turn, calls=len(order), compactions=epoch, prompt_tokens=prompt_tokens,
                say_tokens=sum(n for n, s in zip(say_tokens, says) if s[0] == "say"), user_tokens=sum(n for n, s in zip(say_tokens, says) if s[0] == "user"),
                say_carry=sum(n * (last[s[2]] - s[1]) for n, s in zip(say_tokens, says)))
    return info, rows


def call_rows(info, index, row, args_tokens, result_tokens, turns_left, context):
    sizes, printers = {}, {}
    for kind, size in row["parts"]:
        sizes[kind] = sizes.get(kind, 0) + size
        if kind not in ("edit", "setup", "other"):
            printers[kind] = printers.get(kind, 0) + 1
    if not printers:
        printers = {kind: 1 for kind in sizes}
    total, shares = sum(sizes.values()) or 1, sum(printers.values())
    for kind in sizes:
        yield dict(source=info["source"], config=info["config"], session=info["session"], call=index, turn=row["turn"], turns_left=turns_left, tool=row["tool"], kind=kind, pure=len(sizes) == 1,
                   steps=len(row["parts"]), args_tokens=args_tokens * sizes[kind] / total, result_tokens=result_tokens * printers.get(kind, 0) / shares, call_result_tokens=result_tokens,
                   failed=row["failed"], fail_kind=row["fail_kind"], masked=row.get("masked"), context=context, answered=row["answered"], way=row["way"] if kind == "edit" else None,
                   retyped=row["retyped"], repeat_shown=row["repeat_shown"], repeat_written=row["repeat_written"])


def work(path):
    import tiktoken
    coder = tiktoken.get_encoding("o200k_base")

    def count(texts):
        # A long run of one character overflows the stack of tiktoken.
        return [sum(len(coder.encode_ordinary(t[i : i + 8000].encode("utf-8", "replace").decode())) for i in range(0, len(t), 8000)) for t in texts]

    reader = read_nebius if path.endswith(".parquet") else read_pi if "/pi/" in path else read_claude
    sessions, calls = [], []
    for info, events in reader(path):
        info, rows = measure(info, events, count)
        sessions.append(info)
        calls += rows
    import pyarrow as pa
    return pa.Table.from_pylist(sessions, SESSION()) if sessions else None, pa.Table.from_pylist(calls, CALL()) if calls else None


def SESSION():
    import pyarrow as pa
    text, whole, real = pa.string(), pa.int64(), pa.float64()
    return pa.schema([(n, text) for n in ("source", "session", "config", "model", "scaffold", "task", "language")] + [("resolved", whole)]
                     + [(n, whole) for n in ("used_input", "used_cached", "used_output", "used_reasoning")] + [("used_cost", real)]
                     + [(n, whole) for n in ("turns", "calls", "compactions", "prompt_tokens", "say_tokens", "user_tokens", "say_carry")])


def CALL():
    import pyarrow as pa
    text, whole, real, flag = pa.string(), pa.int64(), pa.float64(), pa.bool_()
    return pa.schema([("source", text), ("config", text), ("session", text), ("call", whole), ("turn", whole), ("turns_left", whole), ("tool", text), ("kind", text), ("pure", flag), ("steps", whole),
                      ("args_tokens", real), ("result_tokens", real), ("call_result_tokens", whole), ("failed", flag), ("fail_kind", text), ("masked", text), ("context", whole), ("answered", flag), ("way", text),
                      ("retyped", real), ("repeat_shown", real), ("repeat_written", real)])


def check():
    cases = {
        "cd /a && sed -n '1,20p' b.py": ["read"], "sed -i 's/a/b/' x.py": ["edit"], "grep -rn 'a|b' src | head -20": ["search"],
        "ls -la && cat x | head": ["list", "read"], "python -m pytest tests -q 2>&1 | tail -5": ["test"], "cargo test foo": ["test"],
        "python3 - <<'EOF'\np='a.py'\ns=open(p).read()\nopen(p,'w').write(s)\nEOF\ngit diff": ["edit", "git"],
        "cat > /tmp/repro.py <<'EOF'\nimport a; print(1)\nEOF\npython /tmp/repro.py": ["scratch", "scratch"],
        "python -c \"import x; print(x.y)\"": ["scratch"], "git grep foo": ["search"], "cat > src/new.py << 'EOF'\nx = 1\nEOF": ["edit"],
        "edit --file a.py 1:2 <<'EOF'\nx\nEOF": ["edit"], "find . -name '*.py' | xargs grep foo": ["list"], "go build ./... && go vet ./...": ["build", "build"],
        "timeout 60 pytest x": ["test"], "FOO=1 npm run build": ["build"], "pip install -e .": ["setup"], "cat a.py 2>/dev/null": ["read"],
    }
    for command, expected in cases.items():
        got = [p[0] for p in shell_parts(command)]
        assert got == expected, (command, got, expected)
    shown = set(key_lines("12:    return value_of_the_thing\n"))
    assert seen_share("    return value_of_the_thing\n    something_new_and_long()", shown)[0] > 0.4
    events = [("call", 1, "bash", {"command": "cat a"}), ("result", 1, "x" * 40, False), ("call", 2, "bash", {"command": "cat a"}), ("result", 2, "x" * 40, False), ("say", "done")]
    info, rows = measure(dict(source="s", config="c", session="i", prompt="p"), events, lambda texts: [len(t) for t in texts])
    assert info["turns"] == 3 and [r["turns_left"] for r in rows] == [2, 1] and [r["repeat_shown"] for r in rows] == [0.0, 1.0]
    print("ok")


def main(base):
    import pyarrow as pa
    import pyarrow.parquet as pq
    paths = sorted(glob.glob(f"{base}/leaderboard/*.parquet") + glob.glob(f"{base}/longtail/*.parquet"), key=os.path.getsize, reverse=True)
    paths += glob.glob(f"{base}/pi/*.jsonl") + glob.glob(f"{base}/commons/*claude_code__*.jsonl")
    with ProcessPoolExecutor(8) as pool:
        tables = list(pool.map(work, paths))
    for name, index in (("sessions", 0), ("calls", 1)):
        table = pa.concat_tables([t[index] for t in tables if t[index] is not None])
        pq.write_table(table, f"{base}/{name}.parquet")
        print(name, table.num_rows)


if __name__ == "__main__":
    check() if sys.argv[1:] == ["--check"] else main(sys.argv[1])
