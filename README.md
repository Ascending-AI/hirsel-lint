# hirsel-lint

Dead code analysis and idiom lints for Hirsel workspaces.

The compiler checks every definition and reports nothing about the ones nobody calls, and it
accepts idioms a model has carried over from other languages. `hirsel-lint` covers both. Its
first reader is a coding agent, so every finding says what to write instead, comes in the
compiler's own machine shape, and is only reported when the linter can prove it.

```
hirsel-lint check [DIR | FILE.hirsel ...] [--fix [--maybe]] [--production]
                  [--only RULE,..] [--skip RULE,..]
                  [--format human|compact|json] [--color auto|always|never]
                  [--snippets | --no-snippets]
hirsel-lint why NAME | MODULE.NAME [DIR]
hirsel-lint explain RULE
hirsel-lint rules [--json]
```

`DIR` is a workspace or package directory holding `hirsel.hcfg`. Named files are linted
without a manifest, so the `DEAD` rules do not run on them. Exit status is 0 for no findings,
1 for findings and 2 when the request could not be carried out, as `hirsel check` exits.

## Rules

| Rule | Reports | Fix |
| --- | --- | --- |
| `DEAD-1` | a function, constant or type no root of the workspace reaches | maybe |
| `DEAD-2` | a definition reached only from tests (`--production`) | none |
| `DEAD-3` | a `.hirsel` file no manifest lists | none |
| `LIT-1` | a numeric type suffix where an expected type already fixes the type | safe |
| `STR-1` | `string.from("..")` of a literal, which is already a `String` | maybe |
| `LIST-1` | `list.new()` followed by pushes, which is a list literal `[a, b]` | maybe |
| `OP-1` | `q = q op e`, which is `q op= e` | safe |
| `SUP-1` | a lint directive that is malformed or gives no reason | none |
| `SUP-2` | a lint directive that suppresses nothing | safe |

`hirsel-lint explain RULE` prints what a rule reports, why, the before and after, and what it
deliberately leaves alone. The catalogue in `src/rules.rs` is the only place a rule is
declared; a test fails if a rule lacks any part of that text or a fixture that expects it.

## Dead code

Reachability is computed per definition over the whole workspace, from roots the manifests
already state: each package's entry function, every `@test` function, the `pub` items of
packages with a registry name (a `local/..` package has no consumer outside its workspace),
and anything a manifest string names. The numbered rules for what uses what are at the top
of `src/dead.rs`.

Uses are matched by name, never by type, and always generously: `head.name` reaches every
definition `name` in a module called `head` or in a package `head` names, and the same
spelling inside a string literal counts too, because templates write Hirsel source. A name
collision therefore keeps a definition alive. The dead set can miss; it does not invent.

Naming one member of a workspace still analyses the whole workspace and reports only inside
that member, because the packages that depend on it hold the uses of its `pub` items.

Definitions that only reference each other are all reported in one run, each saying whether
nothing references it or only unreachable code does. `--fix --maybe` deletes them together.
`hirsel-lint why NAME` prints the chain of uses from a root that keeps a definition live.

## Fixes

`--fix` applies `safe` fixes: behaviour is preserved and the result still checks. `--maybe`
adds fixes that are correct by the linter's evidence but change memory, cost or a `pub`
interface. Fixes are applied in rounds until a round changes nothing. A file a fix would
leave unparseable is not written and the run exits 2, because that is a bug in a rule.

## Suppression

```hirsel
// hirsel-lint: allow DEAD-1 -- the deploy script calls it through `hirsel run`
fn migrate_once() { .. }
```

A directive on its own line covers the next line of code; after code, its own line. The
reason is required. A directive that suppresses nothing is reported, and an `allow DEAD-1`
makes its item a root, so what it calls stays live.

## Foreign modules

A module the manifest lists under `foreign` holds only `pub fn` headers. It is read as
such, so a header no Hirsel code calls is reported by `DEAD-1`: the native function behind
it is unreachable too.

## Output

`check` prints for whoever is reading. On a terminal the format is `human`: colour, and the
source line under each finding with the span underlined. Through a pipe, or when an agent or
CI runs the command, it is `compact`: location, rule, message and help, no colour.

```
app/main.hirsel:10:4: DEAD-1 function `orphan` is never referenced
  help: delete it; if a tool reaches it by name, add `// hirsel-lint: allow DEAD-1 -- <what reaches it>` above it
```

The choice is made in this order: a flag (`--format`, `--color`, `--snippets`,
`--no-snippets`); for colour, `NO_COLOR` and `TERM=dumb`, then `CLICOLOR_FORCE` and
`FORCE_COLOR`; a variable an agent or CI sets (`CLAUDECODE`, `CURSOR_AGENT`, `GEMINI_CLI`,
`AI_AGENT`, `CI`), which selects `compact` even on a terminal; and last whether stdout is a
terminal. To page the human form, pass `--format human --color always` and pipe to `less -R`.

`--format json` (or `--json`) prints one document: `findings` in the shape of the compiler's
diagnostics (`rule`, `message`, `primary`, `causal`, `fixes` as edits with `applicability`),
plus `help`, per-rule `counts`, and `unparsed`, the files the parser refused and nothing was
reported in.

## Installing

With Nix, run it without installing or add it to a project:

```
nix run github:Ascending-AI/hirsel-lint -- check .
```

```nix
{
  inputs.hirsel-lint.url = "github:Ascending-AI/hirsel-lint/v0.3.0";

  outputs = { nixpkgs, hirsel-lint, ... }: {
    devShells.x86_64-linux.default = nixpkgs.legacyPackages.x86_64-linux.mkShell {
      packages = [ hirsel-lint.packages.x86_64-linux.default ];
    };
  };
}
```

The flake also exports `overlays.default`, which adds `pkgs.hirsel-lint`. In `devenv.yaml`,
add `hirsel-lint: { url: github:Ascending-AI/hirsel-lint/v0.3.0 }` under `inputs` and use
`inputs.hirsel-lint.packages.${pkgs.stdenv.hostPlatform.system}.default` in `packages`.

Each [release](https://github.com/Ascending-AI/hirsel-lint/releases) carries a static binary
for Linux x86_64 and aarch64 and a binary for macOS arm64, each with a SHA-256 file. With
Cargo: `cargo install --locked --git https://github.com/Ascending-AI/hirsel-lint --tag v0.3.0`.

## Building

The parser is the compiler's own: `hirsel-core-syntax`, pinned in `Cargo.toml` to a release
tag of `hirsel-lang/hirsel`. `flake.nix` names the same tag and refuses to build when the
two disagree, so move both together.

```
cargo build --release
cargo test
nix build
```

To release, set `version` in `Cargo.toml`, then tag `vX.Y.Z` and push the tag.

Fixtures under `tests/fixtures` state their expectation inline: `//~ RULE` on a line means
exactly that finding is reported there. A finding without an annotation fails, and so does
an annotation without a finding. `NAME.fixed` is the file after fixes reach a fixed point.

## Adding a rule

A rule earns its place when it has hits in real Hirsel code, when it can be decided without
guessing, and when the finding can say what to write instead. Add the catalogue entry, a
fixture with positive and negative cases, and a `.fixed` file if it offers a fix. Before
marking a fix `safe`, apply it across a real workspace and run `hirsel check` on the result.
