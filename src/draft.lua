local lines, defaults = ...
local api = vim.api

local function configure()
  vim.o.laststatus = 0
  vim.o.showmode = false
  vim.o.ruler = false
  vim.o.showcmd = false
  vim.o.fillchars = 'eob: '
  vim.o.mouse = 'a'
  vim.o.mousescroll = 'ver:1,hor:1'
  vim.o.linebreak = true
  vim.o.modeline = false
  vim.o.undofile = false
  vim.o.backup = false
  vim.o.writebackup = false
  vim.bo.filetype = 'markdown'

  api.nvim_set_hl(0, 'Normal', { fg = '#d4bfd6', bg = '#351b23' })
  api.nvim_set_hl(0, 'Visual', { bg = '#714459' })
  api.nvim_set_hl(0, 'Search', { fg = '#351b23', bg = '#e4d7b3' })
  api.nvim_set_hl(0, 'DraftHeading', { fg = '#d49bb2', bold = true })
  api.nvim_set_hl(0, 'DraftMarker', { fg = '#b883ba' })
  api.nvim_set_hl(0, 'DraftStrong', { fg = '#8cb6c5', bold = true })
  vim.cmd([[
    syntax match DraftMarker /^\s*\zs\(#\{1,6}\|[-*+]\)\ze /
    syntax match DraftHeading /^#\{1,6} .*/ contains=DraftMarker
    syntax match DraftStrong /\*\*[^*]\+\*\*/
  ]])
end

local function start()
  -- Never replace a file or dashboard opened by a personal config.
  local draft = api.nvim_create_buf(true, false)
  local options = vim.bo[draft]
  -- :edit can reuse the number of a pristine unnamed buffer, but clears its variables.
  vim.b[draft].draft_buffer = true
  options.bufhidden = 'hide'
  options.swapfile = false
  options.modeline = false
  local undo = options.undolevels
  options.undolevels = -1
  api.nvim_buf_set_lines(draft, 0, -1, false, lines)
  options.undolevels = undo
  options.modified = false
  api.nvim_set_current_buf(draft)
  assert(api.nvim_get_current_buf() == draft)
  if defaults then configure() end
  api.nvim_win_set_cursor(0, { 1, 0 })

  -- Neovim distinguishes a command from a literal argument (fq, rq, @q, etc.).
  vim.keymap.set('n', 'q', function()
    vim.rpcnotify(1, 'draft.quit')
  end, { buffer = draft, nowait = true })
  if #lines == 1 and lines[1] == '' then
    vim.cmd.startinsert()
  else
    vim.cmd.stopinsert()
  end
  vim.rpcnotify(1, 'draft.ready', draft)
end

api.nvim_create_autocmd('VimEnter', {
  once = true,
  callback = function()
    vim.schedule(function()
      if not pcall(start) then vim.rpcnotify(1, 'draft.failed') end
    end)
  end,
})
