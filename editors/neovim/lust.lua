-- Minimal Neovim 0.11+ LSP configuration for lust❤️‍🔥.
-- Place in your Neovim config and ensure `lust` is on PATH.
vim.filetype.add({ extension = { lust = "lust" } })

vim.api.nvim_create_autocmd("FileType", {
  pattern = "lust",
  callback = function(ev)
    local root = vim.fs.root(ev.buf, { "lust.toml", ".git" }) or vim.fn.getcwd()
    vim.lsp.start({
      name = "lust",
      cmd = { "lust", "lsp" },
      root_dir = root,
    })
  end,
})
