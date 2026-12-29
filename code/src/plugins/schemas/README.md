# Schemas

Which schema describes which JSON or YAML file (`package.json`,
`tsconfig.json`, GitHub's workflows…), for the language servers to complete
and check them: the catalog of [SchemaStore.org](https://www.schemastore.org).

A copy is built in, so there is always one. When the last download is a week
old, a newer one is downloaded in the background, once a JSON or YAML server
asks for the schemas (so never for who doesn't edit such files). It is a plain
download, of the same file for everyone. It is used by the servers started
after it; when it fails, the catalog there is stays.

## Using it

```lua
vim.lsp.config("jsonls", {
  settings = { json = { validate = { enable = true } } },
  -- As the server starts: not read before, and never an old one.
  before_init = function(_, config)
    config.settings.json.schemas = require("schemas").json()
  end,
})
```

`yamlls` takes `require("schemas").yaml()` as `settings.yaml.schemas`; turn
off its own download with `schemaStore = { enable = false, url = "" }`.

- `:AbstractSchemas` (`info`) says which catalog is in use;
  `:AbstractSchemas update`, `require("schemas").update()` download it now
- From Rust: `wp_schemas::schemas()`, `wp_schemas::update()`

## Options

`wp_schemas::setup(Config)`, or from Lua, over the current ones:

```lua
require("schemas").setup({
  select = {},      -- only these, by name; empty: all
  ignore = {},      -- not these
  extra = {         -- more; with a name of the catalog's, over that one
    { name = "mine", url = "file:///home/me/mine.json", fileMatch = { "mine.json" } },
    { name = "package.json", url = "file:///home/me/package.json" },
  },
  update_days = 7,  -- a newer catalog after so many days; 0: never
  url = "https://www.schemastore.org/api/json/catalog.json",
})
```

## Inside

| File           | What                                                     |
| -------------- | -------------------------------------------------------- |
| `catalog.rs`   | reading the catalog, choosing from it (no Neovim)        |
| `store.rs`     | the built-in copy, the downloaded one, downloading       |
| `catalog.json` | the built-in copy: names, URLs and files                 |

To renew the built-in copy, from this directory:

```sh
curl -sSfL https://www.schemastore.org/api/json/catalog.json |
  jq -c '{schemas: [.schemas[] | {name, url} + (if (.fileMatch // []) == [] then {} else {fileMatch} end)]}' \
  > src/catalog.json
```

The catalog is copyright Mads Kristensen and contributors, under the
[Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0); the copy
here leaves out its descriptions and versions.
