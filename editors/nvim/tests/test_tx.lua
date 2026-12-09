-- Headless Neovim regression test suite for editors/nvim/plugin/tx.lua.
-- Run: nvim --headless -u NONE -l editors/nvim/tests/test_tx.lua

local function resolve_script_dir()
  local source = debug.getinfo(1, "S").source
  if source:sub(1, 1) == "@" then
    source = source:sub(2)
  end
  return vim.fn.fnamemodify(source, ":p:h")
end

local script_dir = resolve_script_dir()
local plugin_path = vim.fn.fnamemodify(script_dir .. "/../plugin/tx.lua", ":p")

local tmp_root = vim.fn.tempname()
vim.fn.mkdir(tmp_root, "p")
local bin_dir = tmp_root .. "/bin"
local repo_dir = tmp_root .. "/repo"
local other_cwd = tmp_root .. "/other_cwd"
local log_file = tmp_root .. "/tx_calls.log"
vim.fn.mkdir(bin_dir, "p")
vim.fn.mkdir(repo_dir .. "/sub", "p")
vim.fn.mkdir(other_cwd, "p")

-- Write disk fixtures.
vim.fn.writefile({ "disk line 1", "disk line 2" }, repo_dir .. "/sample.txt")
vim.fn.writefile({ "from tx root" }, repo_dir .. "/sub/hello.txt")

-- Build a deterministic mock `tx` executable.
local mock_tx_path = bin_dir .. "/tx"
local mock_tx_script = [=[#!/bin/sh
set -eu
LOG_FILE="${MOCK_TX_LOG:?}"
{
  printf 'CALL'
  for arg in "$@"; do
    printf '\t%s' "$arg"
  done
  printf '\n'
} >> "$LOG_FILE"

cmd="${1:-}"
shift || true

case "$cmd" in
  peek)
    if [ "${MOCK_TX_PEEK_FAIL:-0}" = "1" ]; then
      echo "ERR: staged buffer reverted" >&2
      exit 1
    fi
    if [ "${1:-}" = "--" ]; then
      shift
    else
      case "${1:-}" in
        -*)
          echo "error: unexpected argument '${1}' found" >&2
          exit 2
          ;;
      esac
    fi
    path="${1:-}"
    case "$path" in
      "-evil.txt")
        printf '%s@v1  1..1 (1/1 lines)\n' "$path"
        printf '1|dash file ok\n'
        exit 0
        ;;
      "--root=/tmp/bad")
        printf '%s@v1  1..1 (1/1 lines)\n' "$path"
        printf '1|double dash ok\n'
        exit 0
        ;;
      "a%20b.txt")
        printf 'a%%20b.txt@v1  1..1 (1/1 lines)\n'
        printf '1|hello percent\n'
        exit 0
        ;;
      "100%25.txt")
        printf '100%%25.txt@v1  1..1 (1/1 lines)\n'
        printf '1|double percent\n'
        exit 0
        ;;
      "sample.txt")
        printf 'sample.txt@v2  1..2 (2/2 lines)\n'
        printf '1|staged line 1\n'
        printf '2|disk line 2\n'
        exit 0
        ;;
      "new_staged_only.txt")
        printf 'new_staged_only.txt@v1  1..1 (1/1 lines)\n'
        printf '1|brand new\n'
        exit 0
        ;;
      "1|notes.txt")
        printf '1|notes.txt@v2  1..2 (2/2 lines)\n'
        printf '1|first line\n'
        printf '2|second line\n'
        exit 0
        ;;
      "1|empty.txt")
        printf '1|empty.txt@v1 (empty file)\n'
        exit 0
        ;;
      "malformed.txt")
        printf '1|not a real header\n'
        exit 0
        ;;
      "sub/hello.txt")
        printf 'sub/hello.txt@v2  1..1 (1/1 lines)\n'
        printf '1|staged from tx root\n'
        exit 0
        ;;
      *)
        echo "ERR: no staged buffer for $path" >&2
        exit 1
        ;;
    esac
    ;;
  status)
    if [ "${1:-}" = "--qf" ]; then
      if [ "${MOCK_TX_STATUS_MODE:-colon}" = "tx_root" ]; then
        printf 'sub/hello.txt:1:1: +1 -0 (1 tx, alice)\n'
      else
        printf 'src/foo:bar.rs:12:1: +1 -0 (1 tx, alice)\n'
        printf 'plain.txt:3:4: +2 -1 (1 tx, bob)\n'
      fi
      exit 0
    fi
    exit 1
    ;;
  *)
    echo "unknown command: $cmd" >&2
    exit 1
    ;;
esac
]=]
vim.fn.writefile(vim.split(mock_tx_script, "\n", { plain = true }), mock_tx_path)
vim.fn.setfperm(mock_tx_path, "rwxr-xr-x")

vim.env.PATH = bin_dir .. ":" .. (vim.env.PATH or "")
vim.env.MOCK_TX_LOG = log_file

-- Capture notifications so tests stay quiet and can assert error reporting.
local notifications = {}
vim.notify = function(msg, level)
  table.insert(notifications, { msg = tostring(msg), level = level })
end

-- Load the plugin under test.
dofile(plugin_path)

local function reset_state()
  notifications = {}
  vim.fn.writefile({}, log_file)
  vim.env.TX_ROOT = nil
  vim.env.MOCK_TX_STATUS_MODE = "colon"
  vim.env.MOCK_TX_PEEK_FAIL = nil
  vim.fn.chdir(repo_dir)
  vim.cmd("silent! tabonly")
  vim.cmd("silent! only")
  vim.cmd("enew!")
  for _, buf in ipairs(vim.api.nvim_list_bufs()) do
    if buf ~= vim.api.nvim_get_current_buf() and vim.api.nvim_buf_is_valid(buf) then
      pcall(vim.api.nvim_buf_delete, buf, { force = true })
    end
  end
  vim.wo.diff = false
  vim.fn.setqflist({}, "r")
  vim.cmd("cclose")
end

local function read_calls()
  if vim.fn.filereadable(log_file) == 0 then
    return {}
  end
  local lines = vim.fn.readfile(log_file)
  local calls = {}
  for _, line in ipairs(lines) do
    if line ~= "" then
      local parts = vim.split(line, "\t", { plain = true })
      table.remove(parts, 1) -- drop "CALL"
      table.insert(calls, parts)
    end
  end
  return calls
end

local function assert_eq(actual, expected, msg)
  if not vim.deep_equal(actual, expected) then
    error(
      string.format(
        "%s\n  expected: %s\n  actual:   %s",
        msg or "assertion failed",
        vim.inspect(expected),
        vim.inspect(actual)
      ),
      2
    )
  end
end

local function assert_true(cond, msg)
  if not cond then
    error(msg or "expected truthy value", 2)
  end
end

local tests = {}

table.insert(tests, {
  name = "1. reject newline/CR Ex-command injection in TxOpen and TxDiff",
  fn = function()
    pcall(vim.api.nvim_cmd, { cmd = "TxOpen", args = { "a.txt\nvsplit" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 1, "LF injection executed vsplit in TxOpen")
    assert_true(#notifications > 0, "expected error notification on LF path")

    notifications = {}
    pcall(vim.api.nvim_cmd, { cmd = "TxOpen", args = { "a.txt\rtabnew" } }, {})
    assert_eq(#vim.api.nvim_list_tabpages(), 1, "CR injection executed tabnew in TxOpen")
    assert_true(#notifications > 0, "expected error notification on CR path")

    notifications = {}
    pcall(vim.api.nvim_cmd, { cmd = "TxDiff", args = { "a.txt\nvsplit" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 1, "LF injection executed vsplit in TxDiff")
  end,
})

table.insert(tests, {
  name = "2. prevent CLI flag injection via -- before path in staged_lines",
  fn = function()
    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "-evil.txt" } }, {})
    local calls = read_calls()
    assert_true(#calls >= 1, "expected tx peek call")
    assert_eq(calls[1], { "peek", "--", "-evil.txt", "1..2147483647" }, "missing -- separator")
    assert_eq(vim.api.nvim_buf_get_lines(0, 0, -1, false), { "dash file ok" }, "failed to load -evil.txt")

    vim.fn.writefile({}, log_file)
    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "--root=/tmp/bad" } }, {})
    calls = read_calls()
    assert_eq(calls[1], { "peek", "--", "--root=/tmp/bad", "1..2147483647" }, "missing -- for --root")
    assert_eq(vim.api.nvim_buf_get_lines(0, 0, -1, false), { "double dash ok" }, "failed to load --root path")
  end,
})

table.insert(tests, {
  name = "3. roundtrip percent-encoded filenames in tx:// URIs",
  fn = function()
    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "a\\%20b.txt" } }, {})
    assert_eq(vim.b.tx_path, "a%20b.txt", "tx_path corrupted %20")
    assert_eq(vim.api.nvim_buf_get_lines(0, 0, -1, false), { "hello percent" }, "wrong buffer content")

    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "100\\%25.txt" } }, {})
    assert_eq(vim.b.tx_path, "100%25.txt", "tx_path corrupted %25")
    assert_eq(vim.api.nvim_buf_get_lines(0, 0, -1, false), { "double percent" }, "wrong buffer content")
  end,
})

table.insert(tests, {
  name = "4. TxDiff aborts cleanly when open_staged fails",
  fn = function()
    assert_eq(#vim.api.nvim_list_wins(), 1, "precondition: 1 window")
    vim.api.nvim_cmd({ cmd = "TxDiff", args = { "does_not_exist.txt" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 1, "TxDiff should not open vsplit when open_staged fails")
    assert_eq(vim.wo.diff, false, "TxDiff should not enable diff mode on failure")
    assert_true(#notifications > 0, "expected error notification on failure")
  end,
})

table.insert(tests, {
  name = "5. failed TxOpen or :edit tx://bad does not close user split window",
  fn = function()
    vim.cmd("vsplit")
    local win_count_before = #vim.api.nvim_list_wins()
    assert_eq(win_count_before, 2, "precondition: 2 splits")
    local user_buf = vim.api.nvim_create_buf(true, false)
    vim.api.nvim_buf_set_lines(user_buf, 0, -1, false, { "keep me" })
    vim.api.nvim_win_set_buf(0, user_buf)

    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "missing_file.txt" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 2, "TxOpen error closed user split")
    assert_eq(vim.api.nvim_get_current_buf(), user_buf, "TxOpen error left wrong buffer")

    vim.cmd("edit tx://missing_direct.txt")
    assert_eq(#vim.api.nvim_list_wins(), 2, "direct :edit tx:// error closed user split")
  end,
})

table.insert(tests, {
  name = "6. TxDiff never mutates or locks an already-open user buffer",
  fn = function()
    vim.cmd("edit " .. vim.fn.fnameescape(repo_dir .. "/sample.txt"))
    local orig_buf = vim.api.nvim_get_current_buf()
    vim.api.nvim_buf_set_lines(orig_buf, 0, 1, false, { "unsaved user edit" })
    assert_eq(vim.bo[orig_buf].modified, true, "precondition: buffer modified")
    assert_eq(vim.bo[orig_buf].modifiable, true, "precondition: buffer modifiable")
    assert_eq(vim.bo[orig_buf].readonly, false, "precondition: buffer writable")

    vim.api.nvim_cmd({ cmd = "TxDiff", args = { "sample.txt" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 2, "TxDiff should open 2 diff windows")
    assert_eq(vim.bo[orig_buf].modifiable, true, "TxDiff locked user buffer modifiable=false")
    assert_eq(vim.bo[orig_buf].readonly, false, "TxDiff locked user buffer readonly=true")
    assert_eq(vim.bo[orig_buf].modified, true, "TxDiff cleared modified flag on user buffer")
    assert_eq(
      vim.api.nvim_buf_get_lines(orig_buf, 0, 1, false),
      { "unsaved user edit" },
      "TxDiff altered user buffer contents"
    )

    -- Disk side should be a separate nofile scratch buffer with disk content.
    local disk_buf = nil
    for _, win in ipairs(vim.api.nvim_list_wins()) do
      assert_eq(vim.wo[win].diff, true, "expected diff mode on both windows")
      local b = vim.api.nvim_win_get_buf(win)
      assert_true(b ~= orig_buf, "TxDiff reused user buffer instead of scratch buffer")
      assert_eq(vim.bo[b].buftype, "nofile", "expected nofile scratch buffer in diff")
      if not vim.b[b].tx_staged then
        disk_buf = b
      end
    end
    assert_true(disk_buf ~= nil, "expected dedicated disk scratch buffer")
    local disk_lines = vim.api.nvim_buf_get_lines(disk_buf, 0, -1, false)
    assert_eq(disk_lines, { "disk line 1", "disk line 2" }, "disk diff pane should show disk file")

    -- Also verify TxDiff on a staged file that does not exist on disk yet.
    reset_state()
    vim.api.nvim_cmd({ cmd = "TxDiff", args = { "new_staged_only.txt" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 2, "TxDiff should work when disk file does not exist")
    local new_disk_buf = nil
    for _, win in ipairs(vim.api.nvim_list_wins()) do
      local b = vim.api.nvim_win_get_buf(win)
      if not vim.b[b].tx_staged then
        new_disk_buf = b
      end
    end
    assert_true(new_disk_buf ~= nil, "expected disk scratch buffer for nonexistent file")
    assert_eq(vim.bo[new_disk_buf].buftype, "nofile", "nonexistent disk file should use nofile scratch")
    assert_eq(vim.api.nvim_buf_get_lines(new_disk_buf, 0, -1, false), { "" }, "nonexistent disk file should be empty")
  end,
})

table.insert(tests, {
  name = "7. TxFiles parses filenames containing colons",
  fn = function()
    vim.api.nvim_cmd({ cmd = "TxFiles" }, {})
    local qf = vim.fn.getqflist()
    assert_eq(#qf, 2, "TxFiles dropped filename containing colon")
    local first_name = vim.api.nvim_buf_get_name(qf[1].bufnr)
    assert_true(
      vim.endswith(first_name, "src/foo:bar.rs"),
      "expected filename ending in src/foo:bar.rs, got: " .. first_name
    )
    assert_eq(qf[1].lnum, 12, "wrong lnum for colon filename")
    assert_eq(qf[1].col, 1, "wrong col for colon filename")
    assert_eq(qf[1].text, "+1 -0 (1 tx, alice)", "wrong text for colon filename")
  end,
})

table.insert(tests, {
  name = "8. staged_lines validates header and avoids <digits>| filename collision",
  fn = function()
    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "1|notes.txt" } }, {})
    assert_eq(
      vim.api.nvim_buf_get_lines(0, 0, -1, false),
      { "first line", "second line" },
      "header leaked into buffer content"
    )

    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "1|empty.txt" } }, {})
    assert_eq(
      vim.api.nvim_buf_get_lines(0, 0, -1, false),
      { "" },
      "empty file header leaked into buffer content"
    )

    notifications = {}
    vim.api.nvim_cmd({ cmd = "TxOpen", args = { "malformed.txt" } }, {})
    assert_true(#notifications > 0, "malformed header without @vN should error")
  end,
})

table.insert(tests, {
  name = "9. TxDiff and TxFiles resolve relative paths against TX_ROOT when cwd differs",
  fn = function()
    vim.fn.chdir(other_cwd)
    vim.env.TX_ROOT = repo_dir

    vim.api.nvim_cmd({ cmd = "TxDiff", args = { "sub/hello.txt" } }, {})
    assert_eq(#vim.api.nvim_list_wins(), 2, "TxDiff should open 2 windows")
    local disk_buf = nil
    for _, win in ipairs(vim.api.nvim_list_wins()) do
      local b = vim.api.nvim_win_get_buf(win)
      if not vim.b[b].tx_staged then
        disk_buf = b
      end
    end
    assert_true(disk_buf ~= nil, "expected disk diff buffer")
    assert_eq(
      vim.api.nvim_buf_get_lines(disk_buf, 0, -1, false),
      { "from tx root" },
      "TxDiff did not read disk file relative to TX_ROOT"
    )

    vim.env.MOCK_TX_STATUS_MODE = "tx_root"
    vim.api.nvim_cmd({ cmd = "TxFiles" }, {})
    local qf = vim.fn.getqflist()
    assert_eq(#qf, 1, "expected 1 quickfix entry")
    local qf_name = vim.fn.resolve(vim.fn.fnamemodify(vim.api.nvim_buf_get_name(qf[1].bufnr), ":p"))
    local expected_name = vim.fn.resolve(vim.fn.fnamemodify(repo_dir .. "/sub/hello.txt", ":p"))
    assert_eq(qf_name, expected_name, "TxFiles did not resolve filename against TX_ROOT")
  end,
})

table.insert(tests, {
  name = "10. failed :edit! on tx:// buffer shown in two splits keeps both windows open",
  fn = function()
    vim.cmd("edit tx://sample.txt")
    vim.cmd("vsplit")
    assert_eq(#vim.api.nvim_list_wins(), 2, "precondition: 2 splits showing tx:// buffer")

    vim.env.MOCK_TX_PEEK_FAIL = "1"
    vim.cmd("edit!")
    assert_eq(#vim.api.nvim_list_wins(), 2, "failed :edit! closed another split showing the same tx:// buffer")
  end,
})

local passed = 0
local failed = 0
for _, test in ipairs(tests) do
  reset_state()
  local ok, err = pcall(test.fn)
  if ok then
    passed = passed + 1
    io.write(string.format("PASS: %s\n", test.name))
  else
    failed = failed + 1
    io.write(string.format("FAIL: %s\n  %s\n", test.name, tostring(err)))
  end
end

vim.fn.delete(tmp_root, "rf")
io.write(string.format("\nSummary: %d passed, %d failed\n", passed, failed))
if failed > 0 then
  os.exit(1)
end
os.exit(0)
