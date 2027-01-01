#!/bin/sh
if ! nvim --headless -u NONE -i NONE -n --cmd 'if !has("nvim-0.13") | cquit | endif' --cmd 'qa!' 2>/dev/null; then
    echo 'Composer requires Neovim 0.13 or newer on your PATH.' >&2
    exit 1
fi
