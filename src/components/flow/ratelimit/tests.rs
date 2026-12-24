use super::*;

fn policy(limit: usize, window_secs: u64, max_keys: usize) -> Policy {
    Policy {
        limit,
        window: Duration::from_secs(window_secs),
        max_keys,
    }
}

#[test]
fn window() {
    let policy = policy(5, 10, 2);
    let mut state = State::default();
    let start = Instant::now();
    for line in include_str!("testdata/window.csv").lines().skip(1) {
        let fields: Vec<_> = line.split(',').collect();
        let [sec, key, outcome, remaining, retry] = fields[..] else {
            panic!("bad input: {line}")
        };
        let now = start + Duration::from_secs(sec.parse().unwrap());
        let expected = match outcome {
            "capacity" => Err(Error::Capacity),
            "allow" | "deny" => Ok(Decision {
                allowed: outcome == "allow",
                remaining: remaining.parse().unwrap(),
                retry_after: Duration::from_secs(retry.parse().unwrap()),
            }),
            _ => panic!("bad outcome: {line}"),
        };
        assert_eq!(state.acquire(policy, key, now), expected, "{line}");
    }
}

#[test]
fn concurrent_admission() {
    let limiter = Limiter::new(policy(17, 60, 1)).unwrap();
    let count = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..32)
            .map(|_| {
                scope.spawn(|| {
                    (0..4)
                        .filter(|_| limiter.try_acquire("one").unwrap().allowed)
                        .count()
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum::<usize>()
    });
    assert_eq!(count, 17);
}

#[test]
fn invalid_policy() {
    for p in [policy(0, 1, 1), policy(1, 0, 1), policy(1, 1, 0)] {
        assert!(matches!(Limiter::new(p), Err(Error::InvalidPolicy)))
    }
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn wait_rechecks_after_each_wake() {
    let limiter = Arc::new(Limiter::new(policy(1, 1, 2)).unwrap());
    let start = Instant::now();
    assert!(limiter.wait("a").await.unwrap().allowed);
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..2 {
        let l = Arc::clone(&limiter);
        tasks.spawn(async move {
            assert!(l.wait("a").await.unwrap().allowed);
            start.elapsed()
        });
    }
    tokio::task::yield_now().await;
    assert!(limiter.try_acquire("b").unwrap().allowed);
    for second in [1, 2] {
        assert_eq!(
            tasks.join_next().await.unwrap().unwrap(),
            Duration::from_secs(second)
        );
    }
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn cancellation_and_capacity() {
    let limiter = Limiter::new(policy(1, 1, 1)).unwrap();
    assert!(limiter.try_acquire("a").unwrap().allowed);
    assert_eq!(limiter.wait("b").await, Err(Error::Capacity));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), limiter.wait("a"))
            .await
            .is_err()
    );
    tokio::time::advance(Duration::from_millis(800)).await;
    assert!(limiter.try_acquire("b").unwrap().allowed);
}

#[test]
fn independent_policies() {
    let login = Limiter::new(policy(1, 60, 1)).unwrap();
    let read = Limiter::new(policy(3, 60, 1)).unwrap();
    for attempt in 1..=4 {
        assert_eq!(login.try_acquire("user:42").unwrap().allowed, attempt <= 1);
        assert_eq!(read.try_acquire("user:42").unwrap().allowed, attempt <= 3);
    }
}
