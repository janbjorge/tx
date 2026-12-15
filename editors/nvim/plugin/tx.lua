local M = {}

local function tx_command(args)
  -- Without an actor, human reads would be recorded as the shared default "agent".
  local actor = vim.env.TX_AGENT
  local command = { "tx", "--agent", (actor and actor ~= "") and actor or "nvim" }
  for _, arg in ipairs(args) do
    table.insert(command, arg)
  end
  return vim.fn.systemlist(command)
end

local function show_error(message)
  vim.notify(message, vim.log.levels.ERROR)
end

local function validate_path(path)
  if not path or path == "" then
    return false, "tx: path must not be empty"
  end
  if path:find("[\r\n]") then
    return false, "tx: path must not contain newline or carriage return"
  end
  return true, nil
end

local function is_absolute(path)
  return path:sub(1, 1) == "/" or path:match("^%a:[/\\]") ~= nil
end

local function resolve_disk_path(path)
  if is_absolute(path) then
    return path
  end
  local root = vim.env.TX_ROOT
  if root and root ~= "" then
    return root:gsub("/+$", "") .. "/" .. path
  end
  return path
end

local function staged_lines(path)
  local valid, validation_error = validate_path(path)
  if not valid then
    return nil, validation_error
  end
  local output = tx_command({ "peek", "--", path, "1..2147483647" })
  if vim.v.shell_error ~= 0 then
    return nil, table.concat(output, "\n")
  end
  local header = output[1]
  if not header or not header:match("@v%d+") then
    return nil, "tx returned no staged buffer for " .. path
  end
  if header:match("@v%d+%s+%(empty file%)$") then
    return {}, nil
  end
  local lines = {}
  for index = 2, #output do
    local value = output[index]
    local number, text = value:match("^(%d+)|(.*)$")
    if number then
      table.insert(lines, text)
    elseif index == 2 and value:match("%(empty file%)") then
      return {}, nil
    end
  end
  return lines, nil
end

local function staged_uri(path)
  return "tx://" .. path:gsub("%%", "%%25")
end

local function staged_path(uri)
  local path = uri:gsub("^tx://", "")
  return vim.uri_decode(path)
end

local function populate_staged_buffer(buf, path, lines)
  vim.bo[buf].buftype = "nofile"
  vim.bo[buf].bufhidden = "wipe"
  vim.bo[buf].swapfile = false
  vim.bo[buf].buflisted = false
  vim.bo[buf].modifiable = true
  vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
  vim.bo[buf].modifiable = false
  vim.bo[buf].modified = false
  vim.bo[buf].filetype = vim.filetype.match({ filename = path }) or ""
  vim.b[buf].tx_path = path
  vim.b[buf].tx_staged = true
end

local function find_buffer_by_name(name)
  for _, buf in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_is_valid(buf) and vim.api.nvim_buf_get_name(buf) == name then
      return buf
    end
  end
  return nil
end

local function load_buffer(buf, path)
  local lines, error_message = staged_lines(path)
  if not lines then
    show_error(error_message)
    return false
  end
  populate_staged_buffer(buf, path, lines)
  return true
end

local function open_staged(path)
  local valid, validation_error = validate_path(path)
  if not valid then
    show_error(validation_error)
    return false
  end
  local lines, error_message = staged_lines(path)
  if not lines then
    show_error(error_message)
    return false
  end
  local uri = staged_uri(path)
  local buf = find_buffer_by_name(uri)
  if not buf then
    buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, uri)
  end
  populate_staged_buffer(buf, path, lines)
  vim.api.nvim_win_set_buf(0, buf)
  return true
end

local function create_disk_scratch_buffer(path, disk_path)
  local disk_lines = {}
  if vim.fn.filereadable(disk_path) == 1 then
    disk_lines = vim.fn.readfile(disk_path)
  end
  local disk_buf = vim.api.nvim_create_buf(false, true)
  vim.bo[disk_buf].buftype = "nofile"
  vim.bo[disk_buf].bufhidden = "wipe"
  vim.bo[disk_buf].swapfile = false
  vim.bo[disk_buf].modifiable = true
  vim.api.nvim_buf_set_lines(disk_buf, 0, -1, false, disk_lines)
  vim.bo[disk_buf].modifiable = false
  vim.bo[disk_buf].modified = false
  vim.bo[disk_buf].readonly = true
  vim.bo[disk_buf].filetype = vim.filetype.match({ filename = path }) or ""
  vim.b[disk_buf].tx_disk_path = disk_path
  return disk_buf
end

local function diff_staged(path)
  if not open_staged(path) then
    return false
  end
  if not (vim.b.tx_staged and vim.b.tx_path == path) then
    return false
  end
  local disk_path = resolve_disk_path(path)
  local disk_buf = create_disk_scratch_buffer(path, disk_path)
  vim.cmd.diffthis()
  vim.cmd.vsplit()
  vim.api.nvim_win_set_buf(0, disk_buf)
  vim.cmd.diffthis()
  return true
end

local function files_view()
  local output = tx_command({ "status", "--qf" })
  if vim.v.shell_error ~= 0 then
    show_error(table.concat(output, "\n"))
    return
  end
  local items = {}
  for _, value in ipairs(output) do
    local path, line, column, text = value:match("^(.+):(%d+):(%d+): (.*)$")
    if path then
      table.insert(items, {
        filename = resolve_disk_path(path),
        lnum = tonumber(line),
        col = tonumber(column),
        text = text,
      })
    end
  end
  vim.fn.setqflist({}, "r", { title = "tx staged files", items = items })
  vim.cmd.copen()
end

vim.api.nvim_create_autocmd("BufReadCmd", {
  pattern = "tx://*",
  callback = function(args)
    local path = staged_path(args.file)
    if not load_buffer(args.buf, path) then
      local wins = {}
      for _, win in ipairs(vim.api.nvim_list_wins()) do
        if vim.api.nvim_win_get_buf(win) == args.buf then
          table.insert(wins, win)
        end
      end
      if #wins > 0 then
        local alt_buf = vim.fn.bufnr("#")
        local fallback_buf = nil
        if
          alt_buf > 0
          and alt_buf ~= args.buf
          and vim.api.nvim_buf_is_valid(alt_buf)
          and vim.api.nvim_buf_is_loaded(alt_buf)
        then
          fallback_buf = alt_buf
        else
          fallback_buf = vim.api.nvim_create_buf(false, true)
        end
        for _, win in ipairs(wins) do
          vim.api.nvim_win_set_buf(win, fallback_buf)
        end
      end
      pcall(vim.api.nvim_buf_delete, args.buf, { force = true })
    end
  end,
})

vim.api.nvim_create_user_command("TxOpen", function(command)
  open_staged(command.args)
end, { nargs = 1, complete = "file" })

vim.api.nvim_create_user_command("TxDiff", function(command)
  diff_staged(command.args)
end, { nargs = 1, complete = "file" })

vim.api.nvim_create_user_command("TxFiles", files_view, {})

M.resolve_disk_path = resolve_disk_path
M.staged_lines = staged_lines
M.staged_uri = staged_uri
M.staged_path = staged_path
M.open_staged = open_staged
M.diff_staged = diff_staged
M.files_view = files_view

return M
