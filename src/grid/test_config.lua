vim.o.loadplugins = false
vim.o.swapfile = false
vim.o.runtimepath = vim.env.VIMRUNTIME
vim.o.packpath = vim.env.VIMRUNTIME
vim.wait(75)
local original = vim.api.nvim_get_current_buf()
vim.bo[original].buftype = 'nofile'
vim.api.nvim_buf_set_lines(original, 0, -1, false, { 'personal dashboard' })
vim.keymap.set('n', 'Q', function()
  if vim.api.nvim_buf_get_lines(original, 0, -1, false)[1] == 'personal dashboard' then
    vim.cmd('normal! A!')
  end
end)
