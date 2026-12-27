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

vim.api.nvim_create_user_command("LustExplain", function(opts)
  local clients = vim.lsp.get_clients({ bufnr = 0, name = "lust" })
  if #clients == 0 then return end
  clients[1]:request("workspace/executeCommand", {
    command = "lust.explainDiagnostic",
    arguments = { opts.args },
  }, function(_, res)
    if res and res.ok and res.explanation then
      vim.notify(res.explanation.code .. ": " .. res.explanation.summary .. " — " .. res.explanation.advice)
    elseif res and res.error then
      vim.notify(res.error, vim.log.levels.WARN)
    end
  end, 0)
end, { nargs = 1 })
