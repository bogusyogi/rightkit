// rightkit-memory-client 0.1.0 (published as rightkit-memory until 0.1.2) consumed by exact registry
// pin: write screening, scope slugs, the membrane schema check and the engine's tier type at the
// backend boundary. No external membrane binary is run.
use rightkit_memory_client::backend::types::path_to_scope;
use rightkit_memory_client::backend::{BindingState, MembraneHandle, MemoryTier};
use rightkit_memory_client::membrane::{check_schema, LocatorRoots, BINARY_NAME, SUPPORTED_MAJOR};
use rightkit_memory_client::screen;
use std::collections::BTreeMap;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{SystemTime, UNIX_EPOCH};

fn check(ok: bool, what: &str) {
    if ok {
        println!("ok: {what}");
    } else {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
}

fn roots_of(dir: &Path) -> LocatorRoots {
    LocatorRoots {
        membrane_state: Some(dir.join("state")),
        pulse_helpers: Vec::new(),
        // The pinned 0.5 consumer and 0.6 candidate exercise the same on-disk fixture.
        shared_runtime: Some(dir.join("current/bin")),
    }
}

type Seen = (BindingState, Option<PathBuf>, u64);

fn bound_binary(handle: &MembraneHandle) -> Option<PathBuf> {
    handle
        .refusal()
        .and_then(|refusal| refusal.binary)
        .or_else(|| handle.verified_payload().map(|payload| payload.binary))
        .and_then(|binary| binary.canonicalize().ok())
}

fn read_shared() -> Seen {
    let (handle, epoch) = MembraneHandle::shared_with_epoch();
    (handle.binding_state(), bound_binary(&handle), epoch)
}

fn refresh_and_read() -> Seen {
    MembraneHandle::refresh();
    read_shared()
}

fn one_identity_per_epoch<'a>(mut all: impl Iterator<Item = &'a Seen>) -> bool {
    let mut by_epoch = BTreeMap::new();
    all.all(|(state, binary, epoch)| {
        *by_epoch.entry(*epoch).or_insert((*state, binary)) == (*state, binary)
    })
}

fn rebind_race() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 40;
    const STRESS_READS: usize = 100;
    const STRESS_FLIPS: usize = 200;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let base = std::env::temp_dir().join(format!(
        "rk-memory-client-rebind-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir(&base).expect("create a fixture directory no one else holds");
    let verify = |ok: bool, what: &str| {
        if !ok {
            let _ = std::fs::remove_dir_all(&base);
        }
        check(ok, what);
    };
    let with = base.join("with");
    let without = base.join("without");
    std::fs::create_dir_all(with.join("current/bin"))
        .expect("create the root that holds a payload");
    std::fs::create_dir(&without).expect("create the empty root");
    std::fs::write(with.join("current/bin").join(BINARY_NAME), b"x")
        .expect("write the stand-in payload");
    let expected = with
        .join("current/bin")
        .join(BINARY_NAME)
        .canonicalize()
        .expect("resolve the stand-in payload");

    MembraneHandle::use_locator_roots(roots_of(&without));
    verify(
        MembraneHandle::refresh().is_off(),
        "a root with no payload binds nothing",
    );
    let start_epoch = MembraneHandle::epoch();

    let barrier = Barrier::new(THREADS + 1);
    let mut settled: Vec<Seen> = Vec::with_capacity(ROUNDS);
    let joined: Vec<Option<Vec<Option<Seen>>>> = std::thread::scope(|scope| {
        let mut workers = Vec::with_capacity(THREADS);
        for _ in 0..THREADS {
            workers.push(scope.spawn(|| {
                let mut seen = Vec::with_capacity(ROUNDS);
                for _ in 0..ROUNDS {
                    barrier.wait();
                    seen.push(catch_unwind(refresh_and_read).ok());
                    barrier.wait();
                }
                seen
            }));
        }
        let mut previous = start_epoch;
        for round in 0..ROUNDS {
            let refused = round % 2 == 0;
            MembraneHandle::use_locator_roots(roots_of(if refused { &with } else { &without }));
            barrier.wait();
            barrier.wait();
            let pair = read_shared();
            let target = if refused {
                (BindingState::Refused, Some(expected.clone()))
            } else {
                (BindingState::Unbound, None)
            };
            verify(
                (pair.0, pair.1.clone()) == target && pair.2 > previous,
                "the settled binding is the round's target at an advanced epoch",
            );
            previous = pair.2;
            settled.push(pair);
        }
        workers
            .into_iter()
            .map(|worker| worker.join().ok())
            .collect()
    });
    verify(
        joined.iter().all(Option::is_some),
        "no refresh thread panicked",
    );
    let rounds: Vec<Vec<Option<Seen>>> = joined.into_iter().flatten().collect();
    verify(
        rounds
            .iter()
            .all(|seen| seen.len() == ROUNDS && seen.iter().all(Option::is_some)),
        "every reader finished every round without a panic",
    );
    verify(
        (0..ROUNDS).all(|round| {
            rounds
                .iter()
                .all(|seen| seen[round].as_ref() == Some(&settled[round]))
        }),
        "every reader agreed on the round's target state and the same advanced epoch",
    );

    let stress: Vec<Option<Vec<Seen>>> = std::thread::scope(|scope| {
        let mut workers = Vec::with_capacity(THREADS);
        for _ in 0..THREADS {
            workers.push(scope.spawn(|| {
                (0..STRESS_READS)
                    .map(|_| refresh_and_read())
                    .collect::<Vec<Seen>>()
            }));
        }
        for flip in 0..STRESS_FLIPS {
            MembraneHandle::use_locator_roots(roots_of(if flip % 2 == 0 {
                &with
            } else {
                &without
            }));
            std::thread::yield_now();
        }
        workers
            .into_iter()
            .map(|worker| worker.join().ok())
            .collect()
    });
    verify(
        stress.iter().all(Option::is_some),
        "no stress thread panicked",
    );
    let stress: Vec<Vec<Seen>> = stress.into_iter().flatten().collect();
    verify(
        stress
            .iter()
            .all(|seen| seen.windows(2).all(|pair| pair[1].2 >= pair[0].2)),
        "no thread ever saw the epoch go down while roots changed under it",
    );
    verify(
        one_identity_per_epoch(
            settled
                .iter()
                .chain(rounds.iter().flatten().flatten())
                .chain(stress.iter().flatten()),
        ),
        "every epoch names one binding in every observation",
    );
    let max_epoch = settled
        .iter()
        .chain(stress.iter().flatten())
        .map(|seen| seen.2)
        .max()
        .unwrap_or(start_epoch);

    MembraneHandle::use_locator_roots(roots_of(&without));
    let emptied = refresh_and_read();
    verify(
        emptied.0 == BindingState::Unbound && emptied.1.is_none() && emptied.2 >= max_epoch,
        "the last change, to the empty root, leaves nothing bound",
    );
    MembraneHandle::use_locator_roots(roots_of(&with));
    let refused = refresh_and_read();
    verify(
        refused.0 == BindingState::Refused
            && refused.1.as_ref() == Some(&expected)
            && refused.2 > emptied.2
            && read_shared() == refused,
        "a refresh after the last change binds the payload root and a fresh read holds it",
    );

    let _ = std::fs::remove_dir_all(&base);
}

fn main() {
    check(!screen("").is_admit(), "empty memory is rejected");
    check(
        screen("The MyApp desktop UI lives in apps/myapp-desktop.").is_admit(),
        "a durable fact is admitted",
    );
    check(
        path_to_scope("D:/work/app") == "D--work-app",
        "path_to_scope slug",
    );
    let doc = serde_json::json!({ "schema": format!("membrane.status.v{SUPPORTED_MAJOR}") });
    check(
        check_schema(&doc, &["membrane.status"]).is_ok(),
        "supported schema accepted",
    );
    check(
        MemoryTier::parse("SEMANTIC") == Some(MemoryTier::Semantic)
            && MemoryTier::Semantic.as_str() == "Semantic",
        "the backend tier is the engine's, with its wire names",
    );
    check(
        MemoryTier::Semantic.rank() > MemoryTier::Working.rank(),
        "the engine's tier ranks are available through the client",
    );
    rebind_race();
}
