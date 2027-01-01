vim.o.loadplugins = false
vim.api.nvim_create_buf = function() error('config prevented buffer creation') end
