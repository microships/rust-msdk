# Rust MSDK

Rust library for composing Microships applications. The `configs` module loads [MSA 0.4.0, format 3](https://github.com/microships/msa/tree/v0.4.0) bindings for Entry and Exit.

## Try the example

Use a Rust toolchain supporting edition 2024. Run from this checkout.

```sh
MSA_ENV=local cargo run --locked --example factory
MSA_ENV=stage cargo run --locked --example factory
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo doc --locked --no-deps
```

To use this unreleased checkout in another crate, add a path dependency in its Cargo.toml.

```toml
[dependencies]
rust-msdk = { path = "/absolute/path/to/rust-msdk" }
```

## Load at startup

```rust
use rust_msdk::configs;

// In the composition root
let app = configs::load(".", "")?;
let store = user_store(&app.exit)?;
// Inject store into Core. Give entry factories &app.entry.
```

[The factory example](examples/factory.rs) builds a plan for SQLite in local and memory in stage. It opens no database. Each factory calls `exits.get("userStore")`, checks `port.contract`, matches on `port.adapter.name.as_str()` and reads only its own parameters.

| API | Result |
| --- | --- |
| `configs::load(root, env)` | `Result<Config, Error>` for literal plugs |
| `configs::load_with_policy(root, env, allow)` | Same snapshot with authorized input resolution |
| `configs::load_ports(Zone::Exit, env)` | Fresh load from the working directory, returning only the requested zone |
| `app.entry.get(key)`, `app.exit.get(key)` | `Option<&Port>` with zone, key, contract and adapter |
| `ports.len()`, `ports.is_empty()` | Number of ports and whether the zone is empty |
| `app.variable(name)` | Public file value as `Option<&str>` |
| `port.adapter.params.text/integer/float/boolean(key)` | `Option` of `&str`, `i64`, `f64` or `bool` |

Pass `&Ports` to each factory. The returned port borrows the snapshot. If a worker must own a shared snapshot beyond startup, use `Arc<Config>`. When an adapter must outlive the snapshot, copy only the settings it needs into its constructor.

## Trusted input policy

The production example declares two references. Keep this allowlist in trusted application code. The host should also check that the release is the one it intends to run.

```rust
use rust_msdk::configs::{self, Reference, Zone};

fn allow(r: &Reference) -> bool {
    r.name == "users" && r.version == "1.0.0" && r.env == "production"
        && r.zone == Zone::Exit && r.port == "userStore" && r.adapter == "mysql"
        && matches!((r.param.as_str(), r.variable.as_str(), r.secret),
            ("host", "USERS_HOST", false) | ("password", "USERS_PASSWORD", true))
}

// let app = configs::load_with_policy("examples/users", "production", allow)?;
```

See [the configuration tests](tests/configs.rs) for isolated process and private file examples.

## Binding model

The identity of a port is `(zone, pKey)`. The same key can appear in both zones. A contract may have several compatible implementations, and one implementation can support several contracts. The selected environment supplies exactly one plug for each port.

```text
(zone, pKey, environment) -> (adapter name, typed parameters)
(exit, userStore, local)  -> (sqlite, { path = "users.db" })
(exit, userStore, stage)  -> (memory, {})
```

A dedicated factory per port is a convenient application convention. The factory knows its port key. The plug chooses the adapter. The application registers constructors, checks implementation-specific constraints, manages resources and injects the resulting interface into Core.

```mermaid
flowchart LR
  P[ports.toml] --> L[Load and validate]
  A[adapters.toml] --> L
  E["plugs/&lt;env&gt;.toml"] --> L
  L --> I[Authorize and resolve inputs]
  I --> C[Config]
  C --> F[Port factory]
  F --> D[Concrete adapter]
  D -->|implements| K[Core interface]
```

## Files and lifetime

Pass the project root that contains [`.mship/`](examples/users/.mship). Each load reads the manifest, selected public settings and both inventories, catalogs and plug files. Empty zones use empty TOML files. The SDK validates command declarations without executing them.

| File under `.mship/` | Purpose |
| --- | --- |
| `mship.toml` | Release identity, format and optional default environment |
| `variables/<env>.env` | Required public engine settings |
| `config/<zone>/ports.toml` | Contracts and entry transport or exit operations |
| `config/<zone>/adapters.toml` | Compatible implementations and parameter types |
| `config/<zone>/plugs/<env>.toml` | Adapter selection and flat parameters |
| `secrets/<env>.env` | Optional, read only for authorized private inputs missing from the process |

Environment precedence is the explicit argument, process `MSA_ENV`, manifest `env`, then `local`. Empty selectors are skipped. Valid names are `local`, `stage` and `production`. The older `prod` spelling is rejected.

Load once per startup attempt. Lookups perform no disk or environment reads. An existing snapshot is independent of subsequent changes. Call the loader again to create a new snapshot. The SDK has no global cache, background watcher or automatic retry.

## Values and failures

- Read both settings files as UTF-8 `NAME=value`. Values are literal after the first equals sign. Public engine settings stay separate from plug references. The host selects allowed engine overrides from the process and validates them.
- Exact scalar types are `string`, `integer`, finite `float`, `boolean` and `secret`. Accessors never coerce values. Check the accessor result before construction.
- `$NAME` requests a scoped input. `$$price` yields the literal `$price`. Expansion happens once. Public string references read only authorized process values. Secrets require a reference. A present process value overrides the private file, including an empty value that fails validation.
- Missing plugs, incompatible contracts or transports, unknown parameters, type mismatches, denied references and missing or empty referenced inputs abort the load. No partial configuration is returned. Keep resolved values out of logs.
- Use trusted project directories. Run `mua vet --all` in the application to validate every environment and HTTP routing, including origin and route collisions. The library binds the selected environment. It does not send requests, launch commands, open databases or test supplier readiness.

## License

[MIT](LICENSE). Include the copyright and permission notices when distributing copies or substantial portions.
