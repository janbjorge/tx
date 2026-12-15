-- Run from the repo root:
--   nvim --headless -u NONE -l editors/nvim/tests/actor.lua
-- Checks that the plugin names its actor on every tx call.
local source = debug.getinfo(1, "S").source:sub(2)
local plugin = vim.fn.fnamemodify(source, ":p:h:h") .. "/plugin/tx.lua"
local tx = dofile(plugin)

local bin = vim.fn.tempname()
vim.fn.mkdir(bin, "p")
local log = bin .. "/args"
local fake = bin .. "/tx"
vim.fn.writefile({ "#!/bin/sh", 'echo "$@" >> "' .. log .. '"', "echo 'a.txt@v1 (empty file)'" }, fake)
vim.uv.fs_chmod(fake, 493)
vim.env.PATH = bin .. ":" .. vim.env.PATH

local function actor_of_next_call(agent)
  vim.env.TX_AGENT = agent
  vim.fn.delete(log)
  tx.staged_lines("a.txt")
  local line = vim.fn.readfile(log)[1]
  return line:match("^%-%-agent (%S+) peek")
end

assert(actor_of_next_call(nil) == "nvim", "default actor must be nvim")
assert(actor_of_next_call("alice") == "alice", "TX_AGENT must win")
vim.cmd("qa!")
