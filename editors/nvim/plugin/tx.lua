local M = {}

local function tx_command(args)
  local command = { "tx" }
  for _, arg in ipairs(args) do
    table.insert(command, arg)
  end
  return vim.fn.systemlist(command)
end

local function show_error(message)
  vim.notify(message, vim.log.levels.ERROR)
end

local function staged_lines(path)
  local output = tx_command({ "peek", path, "1..2147483647" })
  if vim.v.shell_error ~= 0 then
    return nil, table.concat(output, "\n")
  end
  local lines = {}
  local found_header = false
  for _, value in ipairs(output) do
    local number, text = value:match("^(%d+)|(.*)$")
    if number then
      found_header = true
      table.insert(lines, text)
    elseif value:match("%(empty file%)") then
      found_header = true
    end
  end
  if not found_header then
    return nil, "tx returned no staged buffer for " .. path
  end
  return lines, nil
end

local function staged_path(uri)
  local path = uri:gsub("^tx://", "")
  return vim.uri_decode(path)
end

local function load_buffer(path)
  local lines, error_message = staged_lines(path)
  if not lines then
    show_error(error_message)
    return false
  end
  vim.bo.buftype = "nofile"
  vim.bo.bufhidden = "wipe"
  vim.bo.swapfile = false
  vim.bo.modifiable = true
  vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
  vim.bo.modifiable = false
  vim.bo.modified = false
  vim.bo.filetype = vim.filetype.match({ filename = path }) or ""
  vim.b.tx_path = path
  vim.b.tx_staged = true
  return true
end

local function open_staged(path)
  vim.cmd("edit " .. vim.fn.fnameescape("tx://" .. path))
end

local function diff_staged(path)
  open_staged(path)
  vim.cmd("diffthis")
  vim.cmd("vsplit " .. vim.fn.fnameescape(path))
  vim.bo.modifiable = false
  vim.bo.readonly = true
  vim.cmd("diffthis")
end

local function files_view()
  local output = tx_command({ "status", "--qf" })
  if vim.v.shell_error ~= 0 then
    show_error(table.concat(output, "\n"))
    return
  end
  local items = {}
  for _, value in ipairs(output) do
    local path, line, column, text = value:match("^([^:]+):(%d+):(%d+): (.*)$")
    if path then
      table.insert(items, {
        filename = path,
        lnum = tonumber(line),
        col = tonumber(column),
        text = text,
      })
    end
  end
  vim.fn.setqflist({}, "r", { title = "tx staged files", items = items })
  vim.cmd("copen")
end

vim.api.nvim_create_autocmd("BufReadCmd", {
  pattern = "tx://*",
  callback = function(args)
    local path = staged_path(args.file)
    if load_buffer(path) then
      vim.bo.buflisted = false
    else
      vim.api.nvim_buf_delete(args.buf, { force = true })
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

return M
