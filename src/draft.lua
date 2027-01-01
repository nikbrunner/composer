local api = vim.api

local function is_draft(buf)
  -- :edit can reuse the number of a pristine unnamed buffer, but clears its variables.
  return api.nvim_buf_is_loaded(buf) and vim.b[buf].draft_buffer
end

local function snapshot(draft)
  if not is_draft(draft) then draft = nil end
  for _, buf in ipairs(vim.fn.getbufinfo({ bufloaded = 1, bufmodified = 1 })) do
    local buftype = vim.bo[buf.bufnr].buftype
    -- After :saveas, undo can restore the original draft but differ from the saved file.
    if (buf.bufnr ~= draft or buf.name ~= '') and (buftype == '' or buftype == 'acwrite') then
      return 'other_buffer_modified'
    end
  end
  if not draft then return 'missing_draft' end
  return api.nvim_buf_get_lines(draft, 0, -1, false)
end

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

local function setup(draft, text, defaults)
  local lines = vim.split(text, '\n')
  local options = vim.bo[draft]
  vim.b[draft].draft_buffer = true
  -- :bunload keeps buffer variables even if :buffer later reads a file from disk.
  api.nvim_create_autocmd('BufUnload', {
    buffer = draft,
    once = true,
    callback = function() vim.b[draft].draft_buffer = nil end,
  })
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
end

local function reset(draft, expected, text, defaults)
  if not expected and text ~= '' then return end
  local before = expected and vim.split(expected, '\n') or 'missing_draft'
  if not vim.deep_equal(snapshot(draft), before) then return end
  local normal = vim.keycode([[<C-\><C-N>]])

  -- A fresh buffer also clears line undo (U), which survives undolevels=-1.
  local previous = api.nvim_get_current_buf()
  local replacement = api.nvim_create_buf(true, false)
  -- A local bufhidden override can destroy the draft before rollback is possible.
  local hidden = expected and previous == draft and vim.bo[draft].bufhidden
  local ok = pcall(function()
    if hidden and hidden ~= 'hide' then vim.bo[draft].bufhidden = 'hide' end
    setup(replacement, text, defaults)
    -- BufEnter hooks can edit the old draft or another buffer.
    assert(is_draft(replacement) and vim.deep_equal(snapshot(draft), before))
    if expected then vim.cmd('noautocmd bwipeout! ' .. draft) end
  end)
  if not ok then
    api.nvim_set_current_buf(previous)
    if hidden and hidden ~= 'hide' then vim.bo[draft].bufhidden = hidden end
    if is_draft(replacement) then api.nvim_buf_delete(replacement, {}) end
    return
  end
  return replacement, normal .. (text == '' and 'i' or '')
end

local function start(text, defaults)
  -- Never replace a file or dashboard opened by a personal config.
  local draft = api.nvim_create_buf(true, false)
  setup(draft, text, defaults)
  if text == '' then
    vim.cmd.startinsert()
  else
    vim.cmd.stopinsert()
  end
  vim.rpcnotify(1, 'draft.ready', draft)
end

local function request(action, ...)
  if action == 'snapshot' then return snapshot(...) end
  if action == 'reset' then
    local ok, replacement, keys = pcall(reset, ...)
    -- Even if rollback threw, wait for the last interrupt before returning to normal mappings.
    local interrupts = vim.rpcrequest(1, 'draft.reset_finished')
    if interrupts > 0 then
      -- Hooks can queue keys ahead of Esc. Put them back before any remaining typeahead.
      local pending = {}
      while interrupts > 0 do
        local key = vim.fn.getcharstr(0)
        if key == '' then break end
        if key == '\027' then
          interrupts = interrupts - 1
        else
          pending[#pending + 1] = key
        end
      end
      if #pending > 0 then api.nvim_feedkeys(table.concat(pending), 'it', true) end
    end
    if not ok or not replacement then return end
    api.nvim_feedkeys(keys, 'n', false)
    return replacement
  end

  if vim.fn.has('nvim-0.13') == 0 then
    vim.rpcnotify(1, 'draft.failed', 'unsupported_version')
    return
  end

  local text, defaults = ...
  api.nvim_create_autocmd('VimEnter', {
    once = true,
    callback = function()
      vim.schedule(function()
        if not pcall(start, text, defaults) then vim.rpcnotify(1, 'draft.failed') end
      end)
    end,
  })
end

return request(...)
