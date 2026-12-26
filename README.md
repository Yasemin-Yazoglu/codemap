# codemap

A local tool that helps you understand your own Next.js (App Router) codebase:
where things are defined, who uses them, and how requests flow through the app.

**Design rule:** no LLM. Facts come from static analysis, descriptions from your own
`/** ... */` comments.

## Status

```
codemap [-r <project root>] index            # parse + update .codemap/index.db
codemap [-r <project root>] routes           # routes, layouts, route-handler methods
codemap [-r <project root>] show <name>      # definition + which files import it
codemap [-r <project root>] tree <name>      # JSX render tree of a component
codemap [-r <project root>] usages <name>    # where a component is rendered, up to its route
codemap [-r <project root>] props <name>     # props a component receives + where values come from
codemap [-r <project root>] flow <url>       # everything rendered for a route, across files
codemap [-r <project root>] explain <name>   # what it is, what it does, where it is used
codemap [-r <project root>] find <sentence>  # places to change, e.g. find change the x-axis ticks
codemap [-r <project root>] undocumented     # symbols without a /** */ comment
```

Queries re-index automatically; unchanged files are skipped by content hash.

What it understands today:

- TS/TSX/JS/JSX parsing (tree-sitter), tolerant of syntax errors
- Top-level functions, components, hooks, classes, types, variables; `"use client"` / `"use server"`
- Imports and re-exports, resolved through `tsconfig.json` `paths` / `baseUrl` (JSONC supported)
- App Router routes: dynamic / catch-all segments, route groups, nearest layouts and
  `loading` / `error` / `not-found` files, route-handler HTTP methods
- `proxy.ts` (and legacy `middleware.ts`) detection
- JSX render trees, including elements passed as props (e.g. `content={<CustomTooltip />}`)
- Component usages and render flow per route, across files and re-exports
- Props and where their values come from, traced through local variables
- Namespace components (`<UI.Card>` via `import * as UI`)

## Known limitations (planned next)

- "Imported by" is **file-level**, not call-level. A real call graph needs semantic resolution (SCIP / the TS compiler).
- `Component` is a naming heuristic (capitalised function).
- Only top-level declarations; inline `"use server"` actions are not detected.
- `proxy.ts` matcher and auth-check analysis are not implemented.
- Pages Router (`pages/`) is not supported.
- `<Card.Header>` as a property of an object is not resolved.
- Local variables are matched by name per component; shadowed names in callbacks may be wrong.
- Function calls outside of JSX props and local variables are not traced.

## Roadmap

- Semantic matching in `find` with a local embedding model. Today it uses word splitting,
  a small synonym list and the render graph, and only understands English words.
- Show props of library elements in `tree`, follow JSX kept in variables, trace all function calls.
- Security rules (server/client leaks, unprotected actions, env exposure).

The VS Code extension is in `editors/vscode`.

## Explanations in VS Code

Double-click a function or component to view, add, edit or delete its explanation. When its
code changes, it is flagged until you approve or update it. Explanations are stored in
`codemap-notes.json` in your project; commit that file. A renamed or moved function
loses the link to its explanation.

## Development

```
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Layout: `crates/core` (model + SQLite store), `crates/parse` (tree-sitter + resolver),
`crates/nextjs` (framework rules, pure functions), `crates/cli`; `fixtures/mini-next` is a
tiny app used by the integration tests.
