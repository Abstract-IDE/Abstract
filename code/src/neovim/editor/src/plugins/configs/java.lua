--[[
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
────────────────────────────────────────────────
Plugin: nvim-java
Source: https://github.com/nvim-java/nvim-java

Painless Java in Neovim
────────────────────────────────────────────────
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
--]]

return {
    "nvim-java/nvim-java",
    lazy = {
        ft = { "java", "kotlin" },
    },
    -- what its own lazy.lua lists
    dependencies = {
        "nui.nvim",
        "nvim-dap",
        { "JavaHello/spring-boot.nvim", commit = "218c0c26c14d99feca778e4d13f5ec3e8b1b60f0", lazy = true },
    },
    opts = {},
}
