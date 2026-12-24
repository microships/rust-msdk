# Rust MSDK

Rust library for composing Microships applications. The `configs` module loads [MSA 0.4.0, format 3](https://github.com/microships/msa/tree/v0.4.0) bindings for Entry and Exit. The [rate limit component](#rate-limits) controls admissions per key. [Timeouts](#timeouts) bound the time available for an operation. [Retry](#retry) repeats selected failures within that budget. A [circuit breaker](#circuit-breaker) pauses calls to an unhealthy dependency.

[Compose HTTP adapters](#compose-http-adapters) · [Load configuration](#load-at-startup)

## Install v0.2.0

Use a Rust toolchain supporting edition 2024. Add the Git dependency to your application's `Cargo.toml`.

```toml
[dependencies]
rust-msdk = { git = "https://github.com/microships/rust-msdk.git", tag = "v0.2.0", features = ["http", "tokio"] }
```

Choose features according to the operations your application uses.

| Features | Available functionality |
| --- | --- |
| Default | Configuration, composite keys, immediate rate limiting and circuit breaker |
| `http` | HTTP key extraction, Tower admission middleware and HTTP failure classification |
| `tokio` | Waiting for admission, timeouts and retry scheduling |
| `http` and `tokio` | All of the above, including HTTP timeouts and outbound HTTP retries |

## Try the examples

Run these commands from the SDK repository root. The factory example prints the adapter selected for each environment. The breaker example simulates an unhealthy dependency in memory.

```sh
MSA_ENV=local cargo run --locked --example factory
MSA_ENV=stage cargo run --locked --example factory
MSA_ENV=local cargo run --locked --all-features --example http_key
cargo run --locked --all-features --example breaker
cargo fmt --all -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo test --locked --all-features
cargo doc --locked --no-deps --all-features
```

## Compose HTTP adapters

Enable `http` and `tokio` for the complete example. Keep each component alive across calls.

### Incoming requests

Wrap a Tower service using the layers in request order. The example uses `tower::ServiceBuilder` from Tower 0.5.

```rust
use rust_msdk::adapters::http::{keygen, RateLimitLayer, TimeoutLayer};
use rust_msdk::components::flow::{ratelimit::Limiter, timeout};

let limiter = Limiter::new(policy)?;
let budget = timeout::Policy::new(duration)?;

let limit = RateLimitLayer::new(limiter.into(), keygen::by_subject());
let deadline = TimeoutLayer::new(budget);
let service = tower::ServiceBuilder::new()
    .layer(limit)
    .layer(deadline)
    .service(read_user);
```

Pass an owned limiter with `limiter.into()` or clone a shared `Arc<Limiter>`. With just one layer, import `tower::Layer` and call `limit.layer(read_user)`. Service clones share the same limiter. Use separate limiters for independent budgets.

Authentication should insert `keygen::Attributes` before admission. Choose `by_subject()` for one budget per user, `by_subject_and_device()` for one per pair, or `by_remote_ip()` for the TCP peer supplied as a socket address extension. The [configurable example](examples/http_key/main.rs) uses an ordered key specification for custom groupings.

### Outgoing calls

Create a reusable adapter for each component. Each call to `send` must produce a fresh, replay-safe request, body and future.

```rust
use http::StatusCode;
use rust_msdk::adapters::http::{CircuitBreaker, Retry};

let retry_http = Retry::new(retry_policy, [StatusCode::SERVICE_UNAVAILABLE]);
let breaker_http = CircuitBreaker::new(breaker, [
    StatusCode::BAD_GATEWAY, StatusCode::SERVICE_UNAVAILABLE,
]);

let response = retry_http.run(|| breaker_http.run(send)).await?;
```

Here `send` is a reusable function or copyable closure. The breaker sees each attempt. By default only selected statuses count as failures, so an open circuit stops retries. Use `.on_error(...)` to select transport errors. In this order the retry classifier receives `circuit_breaker::Error<E>`. Match only the relevant `Operation` errors. The [retry](examples/retry/main.rs) and [breaker](examples/breaker/main.rs) examples load rules from JSON. The original `retry::run` and `circuit_breaker::run` adapters remain available.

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

The [MSA binding equation](https://github.com/microships/msa/blob/v0.4.0/msd/intro.md#L254) maps directly to the SDK. For `exit.userStore` the lookup is `app.exit.get("userStore")`.

| MSA term | SDK representation | Local example |
| --- | --- | --- |
| Direction `d` | `app.exit` | `exit` |
| Port key `pKey` | Lookup argument | `userStore` |
| Port value `pValue` | `port.adapter` | Selected adapter and parameters |
| Adapter key `aKey` | `port.adapter.name` | `sqlite` |
| Adapter parameters `aValue` | `port.adapter.params` | `path = "users.db"` |

The factory uses `pKey` directly. It needs no separate factory key. A rate limit key identifies a bucket at request time and is independent of this startup lookup.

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

## Rate limits

Create one limiter per rule at startup. The **policy** defines a maximum number of admissions per rolling window. The **key** selects a separate budget on each call. For example, a login handler could use the peer IP and a read handler could use the authenticated subject. Two limiters keep separate histories even for the same key.

| Input | Meaning |
| --- | --- |
| Limit | Positive maximum admissions for each key |
| Window | Positive lifetime of one admission |
| Max keys | Positive maximum distinct keys with live tickets per limiter |

Use stable, bounded keys chosen by the host. An empty key places all its callers in one shared budget. Each limiter keeps state in memory within one process. A restart resets it and replicas have separate budgets.

```rust
use rust_msdk::components::flow::ratelimit::{Limiter, Policy};
use std::time::Duration;

// At startup
let reads = Limiter::new(Policy {
    limit: 2, window: Duration::from_secs(10), max_keys: 1_000,
})?;

// In a request handler
let decision = reads.try_acquire(key)?;
if !decision.allowed {
    // Reject the request using decision.retry_after.
    return Err(TooManyRequests.into());
}
// Run the operation. decision.remaining is the available budget.
```

Immediate admission works without a runtime. Enable the optional `tokio` feature to use `reads.wait(key).await` on a Tokio runtime with time enabled. It returns an allowed decision or an error. Drop the waiting future to cancel it, for example with `tokio::time::timeout`. Both methods return `Error::Capacity` immediately if admitting a new key would evict live tickets.

Run the [public settings example](examples/ratelimit.rs) from the repository root.

```sh
MSA_ENV=local cargo run --locked --example ratelimit
MSA_ENV=stage cargo run --locked --example ratelimit
MSA_ENV=local READ_USER_LIMIT=1 cargo run --locked --example ratelimit
cargo test --locked --all-features
```

The host reads `READ_USER_LIMIT`, `READ_USER_WINDOW_MS` and `READ_USER_MAX_KEYS` from [public settings](examples/users/.mship/variables). The named process overrides take precedence. The example allows two reads in ten seconds per user locally and four in thirty seconds in stage. The third immediate read by user 42 is therefore denied locally. User 7 still has a fresh budget.

### How a slot becomes available

With a limit of two and a ten-second window, the active interval at time *t* is *(t − 10 s, t]*.

| Time | Attempt for A | Live admission times for A | Remaining | Earliest retry on denial |
| --- | --- | --- | --- | --- |
| 0 s | Allowed | 0 | 1 | — |
| 3 s | Allowed | 0, 3 | 0 | — |
| 7 s | Denied | 0, 3 | 0 | 3 s |
| 10 s | Allowed | 3, 10 | 0 | — |

Each admission stays in its key's queue for the full window, even if the work finishes earlier. Denials add nothing. A second queue records admission order across keys. The next attempt removes expired tickets and empty keys, including those belonging to inactive callers. There is no background cleanup task. Each ticket enters and leaves once. Space is bounded by the limit times the maximum number of keys, plus key storage.

Waiting callers sleep outside the lock until the oldest relevant ticket expires. They compete again on wake. The retry delay is an estimate, with no reservation or FIFO guarantee. Cancellation while sleeping consumes no ticket. For HTTP responses, round a positive retry duration up to whole seconds for `Retry-After`.

## Composite keys and HTTP admission

Compile a [key specification](examples/http_key/key.json) at startup. A field names a dimension and selects an extractor from a registry owned by the application. The order in the array is the order in the key.

```json
[
  { "name": "user", "source": "subject" },
  { "name": "device", "source": "device_id" }
]
```

With local defaults the first two phone requests by user 42 succeed, the third returns 429 and the desktop request succeeds. Remove the second field and run again. The desktop request now shares the phone's budget. For simultaneous per-user and per-device limits, create two independent policies. Checking two policies sequentially can consume the first ticket even if the second policy denies admission.

Enable the optional `http` feature. Run the [Tower example](examples/http_key/main.rs) with `cargo run --locked --features http --example http_key`. It sends four in-memory requests. Change the budget without editing code with `READ_USER_LIMIT=1 cargo run --locked --features http,tokio --example http_key`. The HTTP layer calls the limiter immediately and works independently of its optional `tokio` wait feature.

```rust
let sources = keygen::sources();
let generator = Generator::new(&spec, &sources)?;
let service = RateLimitLayer::new(Arc::new(limiter), generator).layer(next);
```

Insert `keygen::Attributes` in the request extensions before admission. The IP extractor expects a `std::net::SocketAddr` extension supplied by the transport. Add your own `Extractor<http::request::Parts>` to the registry before compiling. Each extractor returns `Option<String>`. Cloned layers share state. The response body must implement `Default` for rejections.

For non-HTTP inputs use `Generator<T>` with extractors for your input type. Import the `KeyGenerator` trait, call `generator.generate(&input)?` and pass `k.as_str()` to `limiter.try_acquire`.

| Built-in source | Value |
| --- | --- |
| `subject` | Verified authenticated subject |
| `device_id` | Verified device identifier |
| `route` | Stable operation name or route template |
| `method` | HTTP method |
| `remote_ip` | TCP peer IP without port, with IPv4-mapped addresses normalized |

Supply the first three attributes through trusted authentication and routing code. The built-ins ignore forwarding and identity headers. A proxy can cause several clients to share one peer IP. Use a trusted proxy-aware extractor if required.

- Each generator retains the selected extractors in order. Input values live only for a single call. Empty specifications, duplicate names and unknown sources fail at construction.
- The compact UTF-8 JSON array contains only the ordered values, for example `["42","phone"]`. Both SDKs use the escaping of Go's `encoding/json.Marshal`. Use a dedicated limiter per specification. Keys can contain private identifiers, so keep encoded values out of logs.
- Missing or empty values and keys exceeding 4096 encoded bytes return HTTP 400 before admission. A full window returns 429 with `Retry-After` rounded up to seconds. Unavailable limiter capacity returns 503. Rejections use `Cache-Control: no-store`. The adapter forwards admitted requests without reading the body.

## Timeouts

Enable the `tokio` feature and use a runtime with time enabled. Construct one [policy](src/components/flow/timeout.rs) and call `run` for each operation.

```rust
use rust_msdk::components::flow::timeout::Policy;
use std::time::Duration;

let policy = Policy::new(Duration::from_secs(2))?;
let result = policy.run(store.read_user(id)).await;
```

A fallible operation produces three outcomes. `Ok(Ok(user))` means success, `Ok(Err(error))` preserves the operation's failure and `Err(Elapsed)` means the deadline elapsed. Nested timeouts let the earlier deadline win. Dropping the timeout future cancels its owned work. A future must yield for the timer to run. Detached tasks and blocking operations can outlive the timeout, and writes can still commit.

With both `http` and `tokio`, wrap a Tower service using `TimeoutLayer::new(policy).layer(service)`. It returns 503 when the response deadline expires and preserves inner service errors. The layer times the response future, excluding readiness and subsequent body streaming. Place the rate limit outside the timeout layer to handle excess traffic first.

Run the [example](examples/timeout.rs) from the project root. The host reads `READ_USER_TIMEOUT_MS` from public settings or the process. With a 100 ms budget the 10 ms call succeeds and the 300 ms call expires. At 500 ms both succeed.

```sh
MSA_ENV=local cargo run --locked --features tokio --example timeout
MSA_ENV=local READ_USER_TIMEOUT_MS=500 cargo run --locked --features tokio --example timeout
```

## Retry

Create a policy at startup and pass the operation and retry rule at the call site. A maximum of three retries means at most four calls, including the first attempt. Zero retries still performs the first call. Each invocation starts its own counter. Success, an unselected failure or exhaustion returns the last result immediately.

| Backoff | Delay before retry number *n*, starting at 1 | Example with 100 ms initial and 500 ms cap |
| --- | --- | --- |
| Linear | min(cap, step × n) | 100, 200, 300, 400, 500 ms |
| Exponential | min(cap, initial × 2^(n − 1)) | 100, 200, 400, 500, 500 ms |
| Full jitter | Uniform sample from zero up to the base delay, excluding the upper bound | Wrap either strategy or a custom function |

The built-ins cap the delay before arithmetic can overflow. A zero base delay is immediate. Supply a custom function of the retry number to implement another schedule.

Enable the `tokio` feature for [retry](src/components/flow/retry/mod.rs). Supply a closure that produces a fresh future on each attempt. An outer timeout covers both calls and sleeps.

```rust
use rust_msdk::components::flow::{retry, timeout};
use std::{io, time::Duration};

let policy = retry::Policy::new(3, retry::full_jitter(retry::exponential(
    Duration::from_millis(100), Duration::from_secs(2),
)));
let budget = timeout::Policy::new(Duration::from_secs(5))?;
let operation = policy.run(read, |e: &io::Error| e.kind() == io::ErrorKind::TimedOut);
let result = budget.run(operation).await??;
```

For custom values, use `policy.run_when` and return `Decision::Stop` or `Decision::RetryAfter(min_delay)`. The classifier runs only when retries remain. Dropping the retry future cancels the pending wait or owned operation. Detached tasks can outlive cancellation.

Enable both `tokio` and `http` for the [HTTP adapter](src/adapters/http/retry.rs). The send closure returns a fresh future yielding `Result<http::Response<T>, E>`.

```rust
use http::StatusCode;
use rust_msdk::adapters::http::retry as http_retry;

let statuses = [StatusCode::TOO_MANY_REQUESTS, StatusCode::SERVICE_UNAVAILABLE];
let response = http_retry::run(
    &policy, &statuses, |e: &io::Error| e.kind() == io::ErrorKind::TimedOut, send,
).await?;
```

The adapter drops intermediate responses before sleeping. The caller owns the final response, including a final 503. Run `cargo run --locked --features http,tokio --example retry` to try a [simulated read](examples/retry/main.rs).

### Choosing retryable calls

The [example policy](examples/retry/policy.json) is application configuration. Edit the status list, retry count, strategy, delays and jitter independently. The example simulates a temporary transport failure, then HTTP 503 and finally 200. Removing 503 from the list stops it at the second call. The application chooses the error predicate in code.

- Only repeat operations that are safe to replay. For writes, establish idempotency before enabling retries and reuse the same idempotency key across attempts. Rebuild request bodies each time.
- Only the listed responses and explicitly selected transport errors trigger retries. For selected statuses a valid `Retry-After` in seconds or HTTP date sets a minimum wait. An invalid hint falls back to the configured schedule.
- The server minimum can exceed the local backoff cap. Set an overall deadline so the retry loop cannot outlive the caller's budget. An attempt timeout alone leaves the total duration unbounded by that timeout.

## Circuit breaker

Share one breaker per dependency or operation across callers. The [example policy](examples/breaker/policy.json) trips after two selected failures in ten seconds. It uses a short 250 ms cooldown so the example runs quickly. The host chooses these values and the failure classifier.

| Setting | Meaning |
| --- | --- |
| `failure_threshold` | Count of qualifying failures that trips the circuit |
| `window_ms` | Rolling interval for completed failures, excluding the exact left boundary |
| `open_for_ms` | Fixed time to block new calls after each trip |
| `statuses` | HTTP status codes classified as failures by the adapter |

```mermaid
stateDiagram-v2
  Closed --> Open: threshold reached
  Open --> HalfOpen: fixed cooldown elapsed
  HalfOpen --> Closed: healthy probe
  HalfOpen --> Open: failed probe
  HalfOpen --> HalfOpen: inconclusive probe
```

Failures need not be consecutive. A healthy response while closed leaves recent failures in the window. The call that trips the breaker receives its actual result. While open, calls fail immediately without invoking the operation. After the cooldown the next caller runs a single probe. Other callers are rejected until the probe finishes. A healthy probe clears the failure history. A failed probe starts another cooldown of the same duration. A canceled or neutral probe makes room for another probe.

The breaker uses a monotonic clock and checks elapsed time on demand. State is process-local. Already running operations continue after a trip, but their late results cannot alter the next generation. Use a timeout on the operation so a stalled probe can finish or be canceled.

The [breaker](src/components/flow/circuit_breaker.rs) accepts a factory for a fresh future and works without a specific runtime. Share it by reference or `Arc`. Enable the `http` feature for the outbound HTTP adapter.

```rust
use rust_msdk::components::flow::circuit_breaker::{Breaker, Policy};
use rust_msdk::adapters::http::circuit_breaker as http_breaker;
use http::StatusCode;
use std::{io, time::Duration};

let breaker = Breaker::new(Policy {
    failure_threshold: 5,
    window: Duration::from_secs(10),
    open_for: Duration::from_secs(30),
})?;
let statuses = [StatusCode::BAD_GATEWAY, StatusCode::SERVICE_UNAVAILABLE,
                StatusCode::GATEWAY_TIMEOUT];
let response = http_breaker::run(&breaker, &statuses,
    |e: &io::Error| e.kind() == io::ErrorKind::UnexpectedEof, send).await?;
```

Use `breaker.run(work, is_failure)` for ordinary errors or `breaker.run_when` to classify results as `Outcome::Success`, `Failure` or `Ignore`. A blocked call returns `Error::Open`. Admitted errors are preserved in `Error::Operation`. Dropping the future releases the probe slot.

Run `cargo run --locked --features http,tokio --example breaker` for a [network-free simulation](examples/breaker/main.rs).

### Classification and retry order

The HTTP adapter counts only selected statuses and transport errors. Other 2xx and 3xx responses signal health. Unselected errors and other statuses, including a typical 400, are neutral. The transport-independent component has no HTTP or gRPC codes.

Put the breaker inside retry to count each attempt. Exclude open-circuit rejections from the retry predicate. Put the breaker outside retry to classify only the final result of each logical operation. The retry schedule and the fixed open duration are independent.

## License

[MIT](LICENSE). Include the copyright and permission notices when distributing copies or substantial portions.
