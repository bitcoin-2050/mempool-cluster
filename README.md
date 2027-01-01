# bitcoin2050-mempool-cluster

[![tests](https://github.com/bitcoin-2050/mempool-cluster/actions/workflows/tests.yml/badge.svg?branch=main)](https://github.com/bitcoin-2050/mempool-cluster/actions/workflows/tests.yml) [![crates.io](https://img.shields.io/crates/v/bitcoin2050-mempool-cluster)](https://crates.io/crates/bitcoin2050-mempool-cluster) [![docs.rs](https://img.shields.io/docsrs/bitcoin2050-mempool-cluster)](https://docs.rs/bitcoin2050-mempool-cluster) [![license](https://img.shields.io/badge/license-Apache--2.0-blue)](https://github.com/bitcoin-2050/mempool-cluster/blob/main/LICENSE)

![bitcoin2050-mempool-cluster puts a transaction that pays well, and the parent that it needs, together in a block, before one that pays less.](https://bitcoin2050.org/pictures/mempool-cluster/cover.svg)

A miner has room for one block, and more transactions waiting than fit. Some depend on others. This crate finds the best order for those that do, then fills the block from the best paid down, as nodes do. Nothing in it asks for a transaction: [tasks that wait for others](#tasks-that-wait-for-others) have a best order too.

```sh
cargo add bitcoin2050-mempool-cluster
```

Paste this in `src/main.rs`, then `cargo run --release`:

```rust
use bitcoin2050_mempool_cluster::{FeeAndWeight, fill_block};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // What each one pays in satoshis, what it weighs, and the places in this list of those it spends from.
    let waiting: [(FeeAndWeight, &[usize]); 4] = [
        (FeeAndWeight::transaction(200, 800)?, &[]),     // 0: pays little
        (FeeAndWeight::transaction(9_000, 600)?, &[0]),  // 1: spends from it, and pays a lot
        (FeeAndWeight::transaction(3_000, 1_000)?, &[]), // 2: alone
        (FeeAndWeight::transaction(500, 900)?, &[]),     // 3: alone
    ];
    let room = 2_500; // in weight units

    let block = fill_block(&waiting, room)?;

    println!("take {:?}", block.transactions);
    println!("{} satoshis for {} weight units", block.fee_sats, block.weight_units);
    Ok(())
}
```

It prints the places of those to take, in the order of the block, and what they bring:

```text
take [0, 1, 2]
12200 satoshis for 2400 weight units
```

Taking the best paid first is not enough: a child that pays well cannot be mined before its parent that pays little. Here the two go in together, before a third that pays more than the parent.

| You want to | Look at |
| --- | --- |
| put your own transactions in, and the room of a real block | [the numbers to give](#the-numbers-to-give) |
| choose which tasks to do first | [tasks](#tasks-that-wait-for-others) |
| get a transaction out that is stuck | [the fee of a child](#free-a-transaction-that-is-stuck) |
| know what a transaction really pays to a miner | [chunks](#what-a-transaction-really-pays) |
| know if a replacement is worth it | [two versions](#choose-between-two-versions-of-a-cluster) |
| know why a list is refused | [when it makes no sense](#when-the-cluster-makes-no-sense) |
| know how fast it is | [its speed](#speed) |
| know what it does not do | [the limits](#limits) |

**Want a whole program?** The [cookbook](https://bitcoin2050.org/cookbook/mempool-cluster/) has whole programs made with this crate, to run as they are and to take in your project: [recipes](#recipes).

Use it when you build block templates, decide what to drop from a full mempool or estimate fees. It needs no other crate.

## Speed

| | 64-bit ARM | x86-64 |
| --- | ---: | ---: |
| Order 400 generated clusters | 1.6 ms | 3.5 ms |
| Order a slow cluster seen on the network | 492 ns | 816 ns |
| Order the costliest cluster we know | 32 µs | 66 µs |

A cluster is a set of transactions that depend on each other, directly or not: that is what has to be put in order. On the costliest one, the search stops at the limit of its work, which nobody can make you go past. The order is then a good one, not proved to be the best, and `quality` says so.

One thread. Measure it again: `cargo bench`. Built with `lto = "fat"` and `codegen-units = 1`: put both in the `[profile.release]` of your program to get these times.

## The numbers to give

For each transaction: its fee in satoshis, its weight, and the places in the list of those whose outputs it spends. A node gives all three in `getrawmempool true`: `fees.base`, in bitcoins, `weight` and `depends`. A weight unit is a fourth of a virtual byte: when all you have is a size in virtual bytes, multiply it by 4.

The room of a real block is 3,992,000: the 4,000,000 of the network, less 8,000 kept for the header and the coinbase.

A group that does not fit in what is left is passed over, with those that depend on it, and smaller ones after it may still go in. `quality`, beside the transactions of the block, says whether every group of them was put in its best order.

## Tasks that wait for others

![With eight days left, the accounts then the payment are done, and the cart would not fit.](https://bitcoin2050.org/pictures/mempool-cluster/tasks.svg)

Each task brings something, takes some days, and may wait for others. Read "satoshis" as what a thing brings, "weight" as what it takes. This is for a long list and a large room. With a few large things and little room, a truck or a small memory, try them all instead: `offline-pack` of the [cookbook](https://bitcoin2050.org/cookbook/mempool-cluster/) does.

```rust
use bitcoin2050_mempool_cluster::{FeeAndWeight, FeeRateError, fill_block};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let task = |worth, days| -> Result<FeeAndWeight, FeeRateError> { FeeAndWeight::transaction(worth, days) };
    // What each task brings, its days, and those it waits for.
    let tasks: [(FeeAndWeight, &[usize]); 3] = [
        (task(0, 3)?, &[]),      // 0: the accounts, that bring nothing by themselves
        (task(2_000, 5)?, &[0]), // 1: the cart
        (task(9_000, 4)?, &[0]), // 2: the payment
    ];

    let days_left = 8;
    let plan = fill_block(&tasks, days_left)?;
    println!("do {:?}, in {} days, for {}", plan.transactions, plan.weight_units, plan.fee_sats);
    Ok(())
}
```

```text
do [0, 2], in 7 days, for 9000
```

The accounts, then the payment: the cart would not fit in the day that is left.

With a date, and few things that are large beside it, another choice may be worth more: see [Limits](#limits). The steps of a build have such an order, and the files of a game to download. The [cookbook](https://bitcoin2050.org/cookbook/mempool-cluster/) has these programs, and `order.rs`, to copy, which says it in those words and gives the exact order of any number of tasks that depend on each other.

## Free a transaction that is stuck

![A transaction that pays too little is taken with a child that pays more.](https://bitcoin2050.org/pictures/mempool-cluster/stuck.svg)

It pays too little, and waits. Spend one of its outputs in a new transaction that pays more: miners then take both. This finds the least that this child has to pay for the two of them to be in the next block, by trying:

```rust
use bitcoin2050_mempool_cluster::{FeeAndWeight, fill_block};

/// A child with one input and one output `bc1q…` weighs this much at most.
const CHILD_WEIGHT: i64 = 438;

/// In satoshis. `waiting` is the list of `fill_block`, `stuck` a place in it. `None`: more than `most_sats`.
fn fee_of_the_child(
    waiting: &[(FeeAndWeight, &[usize])],
    stuck: usize,
    room: i64,
    most_sats: i64,
) -> Result<Option<i64>, Box<dyn std::error::Error>> {
    let gets_in = |fee_sats: i64| -> Result<bool, Box<dyn std::error::Error>> {
        let parent = [stuck];
        let mut with_child = waiting.to_vec();
        with_child.push((FeeAndWeight::transaction(fee_sats, CHILD_WEIGHT)?, &parent));
        Ok(fill_block(&with_child, room)?.transactions.contains(&waiting.len()))
    };
    if !gets_in(most_sats)? {
        return Ok(None);
    }
    // Halves: `too_little` never gets in, `enough` always does.
    let (mut too_little, mut enough) = (-1, most_sats);
    while enough - too_little > 1 {
        let middle = too_little + (enough - too_little) / 2;
        if gets_in(middle)? {
            enough = middle;
        } else {
            too_little = middle;
        }
    }
    Ok(Some(enough))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The first one is stuck: the second pays more, and there is room for one of them and a child.
    let waiting: [(FeeAndWeight, &[usize]); 2] =
        [(FeeAndWeight::transaction(100, 600)?, &[]), (FeeAndWeight::transaction(6_000, 600)?, &[])];
    let fee_sats = fee_of_the_child(&waiting, 0, 1_100, 100_000)?.ok_or("too expensive")?;
    println!("a child that pays {fee_sats} satoshis gets it in the next block");
    Ok(())
}
```

```text
a child that pays 10280 satoshis gets it in the next block
```

Take a little more than that: others will come before the next block.

## What a transaction really pays

![A parent pays 1 satoshi per virtual byte; with its child, a miner sees 26.](https://bitcoin2050.org/pictures/mempool-cluster/together.svg)

`linearize` puts one cluster in a line, its best order, cut into chunks: groups to take whole or to leave whole.

```rust
use bitcoin2050_mempool_cluster::{DependencyGraph, FallbackOrder, FeeAndWeight, linearize};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cluster = DependencyGraph::of_list(&[
        (FeeAndWeight::transaction(200, 800)?, &[]),
        (FeeAndWeight::transaction(9_000, 600)?, &[0]),
        (FeeAndWeight::transaction(100, 400)?, &[1]),
    ])?;

    // The second argument only decides between equals.
    let best = linearize(&cluster, &FallbackOrder::by_position())?;

    for chunk in &best.chunks {
        let paid = chunk.fee_and_weight;
        let rate = paid.fee_sats() as f64 / (paid.weight_units() as f64 / 4.0);
        let members = best.mempool_order.iter().filter(|place| chunk.transactions.contains(**place));
        let members: Vec<_> = members.map(|place| place.index()).collect();
        println!("transactions {members:?}, together {rate:.1} satoshis per virtual byte");
    }
    assert_eq!(best.chunks.len(), 2);
    assert_eq!(best.chunks[0].fee_and_weight.fee_sats(), 9_200);
    Ok(())
}
```

```text
transactions [0, 1], together 26.3 satoshis per virtual byte
transactions [2], together 1.0 satoshis per virtual byte
```

The parent alone pays 1 satoshi per virtual byte. With its child it pays 26, and that is what a miner sees.

The chunks come best paid first. A block takes them from the start of the list, and a mempool whose memory is full drops them from the end. When a chunk does not fit in a block, leave the rest of its cluster too: it may depend on it. `fill_block` does it.

## Choose between two versions of a cluster

Someone replaces a transaction. Is the miner better off? Compare what each version earns, at every block size:

```rust
use bitcoin2050_mempool_cluster::{
    DependencyGraph, DiagramComparison, FallbackOrder, FeeAndWeight, FeeRateDiagram, linearize,
};

type Failure = Box<dyn std::error::Error>;

fn earnings(cluster: &DependencyGraph) -> Result<FeeRateDiagram, Failure> {
    let best = linearize(cluster, &FallbackOrder::by_position())?;
    Ok(FeeRateDiagram::of_linearization(cluster, &best.mempool_order)?)
}

fn is_worth_it(before: &DependencyGraph, after: &DependencyGraph) -> Result<bool, Failure> {
    Ok(earnings(after)?.compare(&earnings(before)?) == DiagramComparison::Better)
}

fn main() -> Result<(), Failure> {
    let before = DependencyGraph::of_list(&[(FeeAndWeight::transaction(1_000, 600)?, &[])])?;
    let better = DependencyGraph::of_list(&[(FeeAndWeight::transaction(2_000, 600)?, &[])])?;
    // Pays more in all, and less for its weight: a miner with little room left is worse off.
    let heavier = DependencyGraph::of_list(&[(FeeAndWeight::transaction(2_000, 9_000)?, &[])])?;

    assert!(is_worth_it(&before, &better)?);
    assert!(!is_worth_it(&before, &heavier)?);
    Ok(())
}
```

The two `assert!` hold: paying more is worth it, and weighing far more for it is not. `compare` has four answers: `Better`, `Worse`, `Equal`, and `Incomparable` when each one earns more at some size of block, as with `heavier`.

## When the cluster makes no sense

A list that cannot be is refused, with the place of the transaction at fault: a parent that is not there, a circle, a weight of zero. Here, one that spends from itself:

```rust
use bitcoin2050_mempool_cluster::{DependencyGraph, FeeAndWeight};

let pays = FeeAndWeight::transaction(200, 800).unwrap();
let error = DependencyGraph::of_list(&[(pays, &[0])]).unwrap_err();

assert_eq!(error.to_string(), "transaction 0 lists itself as a parent");
```

## Recipes

Whole programs made with this crate, to run as they are and to take in your project: `cookbook play compare-plans` shows the first one at work, once you have [the command](https://bitcoin2050.org/cookbook/#play-one).

| You want to | Take |
| --- | --- |
| choose between two plans | [compare-plans](https://bitcoin2050.org/cookbook/mempool-cluster/compare-plans/) |
| see a failed build sooner | [fail-fast](https://bitcoin2050.org/cookbook/mempool-cluster/fail-fast/) |
| fill a block from the transactions that wait | [fill-block](https://bitcoin2050.org/cookbook/mempool-cluster/fill-block/) |
| free a transaction that is stuck | [free-a-transaction](https://bitcoin2050.org/cookbook/mempool-cluster/free-a-transaction/) |
| choose what to carry offline | [offline-pack](https://bitcoin2050.org/cookbook/mempool-cluster/offline-pack/) |
| know which task to do first | [order-tasks](https://bitcoin2050.org/cookbook/mempool-cluster/order-tasks/) |
| replace a transaction that waits | [replace-a-transaction](https://bitcoin2050.org/cookbook/mempool-cluster/replace-a-transaction/) |

It is also in [night-sync](https://bitcoin2050.org/cookbook/trades/night-sync/), [satellite-pass](https://bitcoin2050.org/cookbook/trades/satellite-pass/). [Every recipe](https://bitcoin2050.org/cookbook/all/), by trade or by a word.

## Check it yourself

```sh
git clone https://github.com/bitcoin-2050/mempool-cluster
cd mempool-cluster
```

| Command | What it does |
| --- | --- |
| `cargo test` | every test, in ten seconds |
| `cargo bench` | the times of [the table](#speed) |
| `(cd fuzz && cargo +nightly fuzz run --fuzz-dir . linearize)` | tries clusters of its own for as long as you like, once you have `cargo install cargo-fuzz` and a nightly Rust |

What the tests look at:

- Small clusters against every possible order: none pays better than the one given.
- Large ones against the orders of the reference implementation, on clusters its own fuzzing found hard.
- The costliest clusters known, their work counted rather than timed: it stays under a limit, and past it the order given is the simpler one, and `quality` says so.

To read the code, start with `src/graph.rs`, then `src/optimal.rs`; `src/exhaustive.rs` is the obvious way, kept to check the fast one.

## Limits

It is not a mempool: it reads no transaction, and you tell it who depends on whom. When transactions come and go all day, `TransactionGraph` of [bitcoin2050-block-template](https://github.com/bitcoin-2050/block-template), built on this crate, keeps every cluster in order and works again on the ones that change alone. A cluster holds 64 transactions at most, as nodes allow. One made on purpose to be costly gets a good order instead of the best one, so that nobody can make you wait: `quality`, beside the transactions of the block, says when it happened.

A transaction weighs from 1 to 4,194,303 units. One that weighed nothing would have no rate, and no place in an order: it is refused, by its place in the list. Give a task that takes no time the least that you count.

`fill_block` takes from the best paid down: right for a block, where each transaction is small beside the room. To load a truck with a few large things, another choice may bring more. `pack.rs` of [offline-pack](https://bitcoin2050.org/cookbook/mempool-cluster/), to copy, tries them all.

Rust 1.89 or later, on Linux, macOS and Windows.

## License

Copyright 2026 Mounir R'Quiba. Apache License 2.0: keep the LICENSE and NOTICE files if you reuse this code.

To report a bug or send a change, read [CONTRIBUTING.md](CONTRIBUTING.md) first. Part of [Bitcoin 2050](https://bitcoin2050.org).
