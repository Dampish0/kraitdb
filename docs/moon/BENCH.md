# Measuring Krait, PostgreSQL 17 and pgrust

## What ran in this worktree

Only [the offline experiment](../../crates/moon/src/main.rs) ran. Shared
WSL2 Ubuntu 24.04, i5-14600K, 20 logical CPUs exposed, 31 GiB guest RAM,
AVX2, unpinned, other builds possible. The virtual disk and OS caches
matter. No reference database, client, server, container or network in
these timings. The projections in [DESIGN](DESIGN.md) are separate.

Run from the worktree parent in Git Bash, with the supplied moon scripts.
Read inbox.md before each command if coordinating with main. The timed
driver needs a new empty directory on the test volume each time. It
creates six private WAL directories and deliberately refuses collisions.

```sh
timeout 600 sh scripts/sync.sh && timeout 600 wsl -d Ubuntu-24.04 -- bash -s -- moon test --jobs=1 //crates/... < scripts/bt.sh
wsl -d Ubuntu-24.04 -- bash -c 'cd ~/src/kraitdb-moon && export TEST_TMPDIR=$(mktemp -d "$PWD/moon.XXXXXXXX") && timeout 600 bazel-bin/crates/moon/moon_bench'
wsl -d Ubuntu-24.04 -- bash -c 'cd ~/src/kraitdb-moon && MOON_POINTS_ONLY=1 timeout 600 bazel-bin/crates/moon/moon_bench'
```

Bazel passed 24 targets, 256 tests including two new ones. The first
suite executed moon and reused 23 targets. Adding the optional scaling
mode and then its third control rebuilt the driver with all tests cached.
The tables below give ratios of medians of three elapsed times per cell.
These short trials establish scale and expose regressions. They do not
provide confidence intervals. The clock is `Instant::try_now`.

### Snapshot reads

262,144 stable slots, seed 41, uniform 6-bit key from a linear congruential
generator, signed int4 amount from the same word (correlated), about 1/19
NULL. Replace 4,096 different slots in stride 7,919, four per decision.
At cut 512 of 1,024 the point reader sometimes walks past a future version.
Build from in-memory rows and edits took 4.510 ms in the main run. The
flat control paid 2.446 ms once to materialize the same cut. Both costs
are outside query times. All 64 rotations and single keys were checked
before timing. Each timing loop checks observable totals against its
partner where applicable.

| Operation | Calls per pass | Median total ns | ns/call |
|---|---:|---:|---:|
| Flat scalar count and sum, eight selected codes of 64 | 128 | 55,694,750 | 435,115 |
| Eight predecessor searches and reduction | 131,072 | 12,575,193 | 95.94 |
| Flat SIMD count, one code, 32 byte lanes | 1,024 | 7,851,970 | 7,668 |
| One predecessor search for count | 1,048,576 | 14,511,773 | 13.84 |
| Strided slot, snapshot and nullable amount checksum | 1,048,576 | 5,677,444 | 5.41 |

The scalar path handles about 602 M rows/s. SIMD scans about 34.2 GB/s
of hot codes (one byte/row, same 256 KiB reused). It does less work
than the scalar aggregate. Compare **within** each pair. The histories
give 4,535× and 554× respectively for those exact operations. Selection
is supplied as a mask. No dimension scan, arbitrary residual, policy,
SQL, cache validation or maintenance is timed. Checksums in table order
for each pair's shorter run and the point run were −26,240,414,209,808,
3,972,160 and −6,560,104,545,492. The 7,361 (sequence,count,sum)
triples cost 176,664 logical bytes at 24 B each, 0.674 B/base slot
plus 64 initial states. Heads cost 4 B/slot. Flat payload is 5 B/slot.
This excludes capacity, versions, input rows, allocation headers and
build scratch. It says nothing about total process RSS.

Charging the entire 4.510 ms build against already flat columns gives
break-even at 11 mask reductions or 590 counts before new maintenance.
Use measured incremental build and update costs for production. A JIT
with equivalent maintained summaries could use the same algorithm.

### Scaling a shared immutable extent

Fixed total of 4,194,304 lookups, same stride, cut and checksum
−26,240,418,181,968. Each lookup loads an Acquire publication word.
Threads start behind a mutex, creation excluded, joins included. Rotate
three pin frequencies over the passes. Times below are milliseconds.

| Workers | Arc per point | Arc per 64 | Arc per worker | M points/s per-worker pin mode |
|---:|---:|---:|---:|---:|
| 1 | 60.616 | 25.894 | 29.194 | 144 |
| 4 | 160.693 | 19.324 | 10.183 | 412 |
| 8 | 169.354 | 13.074 | 5.018 | 836 |
| 16 | 183.763 | 12.665 | 5.087 | 825 |

At 16 workers one pin per worker beat one per lookup by 36.1× and
one per 64 by 2.49×. Scaling relative to its **own** one-worker result
was only 5.74× and stalled past eight. The 16-worker per-worker runs
spanned 3.30–6.02 ms. In an earlier two-control pilot per-64 beat
per-point by 15.9× at 16 workers but barely scaled beyond four, which
prompted the third control. No writers, root replacement, pin registry,
NUMA control or scheduler isolation here. This measures the cost of
touching a shared reference count plus loop overhead. It does not
identify a unique cause of the remaining plateau.

### Real synchronous WAL, synthetic independent writes

16 threads × 32 decisions. Each appends one 128 B logical payload plus
two 26 B headers including Commit. Warm the first segment with an excluded
decision. Alternate which mode runs first. The serial control holds a
plain outer mutex across append and force. The other lets all writers
enter trunk's Wal. Both wait through their own end, check the flush
pointer and read back every CRC-framed payload, link, decision and final
end after close. No heap work, conflicts, ACK transport or crash test.

| Mode | Wall ms in pass order | sync_data calls/pass | decisions/s | p50 ms | p99 ms |
|---|---|---:|---:|---:|---:|
| Outer lock | 2449, 2438, 2387 | 512 | 210 | 4.95 | 1,148 |
| Concurrent | 447, 471, 421 | 64 | 1,146 | 14.14 | 21.39 |

Nearest ranks 256 and 507 within each 512, then median of each rank.
The concurrent p50 samples were 14.145, 14.818 and 13.069 ms.
Throughput improved 5.46×, p99 fell 53.6× and median latency rose
about 2.86×. An unfair mutex lets one thread reacquire repeatedly and
starves others. The tail ratio is especially sensitive to that control.
The concurrent path achieved eight decisions per force, with 6.98 ms
wall per group versus 4.76 ms serial. With equal service per group the
ideal ratio at that group size would be 8×. Both wrote 92,160 logical
bytes per pass. These are calls to sync_data in a VM, with no assurance
about physical persistence beyond the interface.

## Dedicated harness specification

Build one external controller, one deterministic workload generator and
an independent correctness observer. Store the command, seed, binaries'
hashes, engine build/proof options, schema, supported features, plan,
client trace and raw samples beside each result. A run key includes
engine, hardware profile, configuration, workload, scale, cache state,
clients, cores, offered rate, protocol, durability, topology, repetition
and seed. Export per-second counters and per-request records with
scheduled/send/first-byte/last-byte/commit timestamps, phase, bytes,
result hash, retry chain and SQLSTATE. Never log credentials.

1. Reserve identical bare-metal hosts and NVMe namespaces, a separate
   load generator and identical isolated links. Run one engine at a time
   on the same host, rotating order within each seed. Record CPU model,
   physical/SMT layout, affinity, frequency, power, NUMA, RAM, kernel,
   filesystem, mount flags, NIC and firmware. Pin client and server
   separately for a second loopback series. Check generator headroom
   with extra workers. Cross-check packet and block counters.
2. Record versions including exact pgrust configuration. Match dataset,
   locale, encoding, timezone, isolation, ACK contract, auth, indexes,
   memory including page cache and background workers, CPU allowance
   and checkpoint objectives. Report stock and equally tuned separately.
   Show row-store parity first, then each best supported layout including
   pgrcolumnar and Gravity with build, ingest, refresh and compaction
   costs. Tag missing semantics unsupported. Keep no-sync separate.
3. Calibrate per host with transport echo at each payload and exchange
   count, serial and grouped WAL-size append plus force distributions,
   sequential I/O, memory copy/read, random dependent loads, replication
   transport and minimum fence probe. Test warm resident, fresh cold
   restores and working sets exceeding memory. Avoid clearing caches on
   shared hosts. Validate counts and digests against PG17 before speed.
4. Restore the same logical snapshot per cell, warm until stable for at
   least 60 s and sample for at least 300 s and three checkpoint cycles
   in steady write cells. Use five paired repetitions or more if noisy.
   Sweep 1,2,4,8,16,32,64,128,256 clients independently of 1,2,4,8,...
   physical cores through all, then SMT. Include skew and saturation.
   First closed loop, then open loop at common absolute arrival rates
   through overload. Measure from scheduled arrival to include client
   queueing. Record offered, completed, failed, retried and timed-out work.
5. Report throughput of correct commits, p50/95/99/99.9 and maximum,
   fairness by client, queues, starvation, CPU cycles per success,
   bytes and memory. Compare p99 at equal offered load and capacity
   at an agreed p99 objective. Publish paired median ratios with 95%
   bootstrap intervals over independent runs and raw distributions,
   including failure fractions. Do not average percentiles or silently
   discard failed runs. Show distance to each calibrated bound and
   which constraint was active. Claim 10× only per matched cell with
   lower confidence bound ≥10 and all semantics passing.

| Group | Driver, independent variables and checks |
|---|---|
| 1. OLTP | Unmodified pgbench select-only and stock TPC-B-like, scales 1, 100 and memory-exceeding, simple/extended/prepared separately. TPC-C-like seeded 45/43/4/4/4 new-order/payment/status/delivery/stock-level mix, local and remote warehouses, identical think time and rollback policy. Audit history totals, district orders, balances, stock and uniqueness. Report contention waits, SSI aborts and useful orders/s. |
| 2. Scaling | Cross the sweeps above with uniform, single hot branch, skewed keys, cross-shard transfers and concurrent scans. Plot speedup against each engine's own one-core result and absolute TPS. Log migrations, remote accesses, queue depth, latch time, group size, bandwidth and slowest shard. |
| 3. Efficiency | Slope of steady PSS, private RSS, virtual stack and kernel socket memory versus 0/100/1k/10k idle, then active, prepared and suspended clients. Sample peak and post-GC after a long snapshot. Charge all workers, retries, kernel, compaction and checkpoint drain. Separate logical WAL, filesystem writes, device bytes and replication bytes per committed transaction. |
| 4. Login | Fresh TCP through ReadyForQuery and first result, then churn and bursts with a recorded source port range. Split connect, optional SSL negotiation, trust, password and matched SCRAM settings, success and denied login. Compare equal transport security only. Include client CPU and backlog drops. |
| 5. Bulk | Same seeded narrow, wide, sparse NULL and quoted UTF-8 data, text/CSV and binary where supported. Empty and indexed loads, sorted and random, concurrent readers, malformed tail rollback. Time COPY FROM through durable commit and deferred index/compaction drain separately. COPY TO through final client byte, verify row multiset and byte counts. |
| 6. Analytics | Freeze ClickBench-style data and query list, selectivity, high-cardinality GROUP BY, exact distinct, sort/top-k, unique and duplicate joins, cold compilation and warm plans. Include unseen filters, no summary, summary on, varying update rate and old snapshots. Charge dimension build and private changes. Compare per-query latency, geometric mean, worst regression, rows/bytes skipped, spills, mixed-load OLTP p99 and total CPU. |
| 7. Availability | On disposable independent machines record durable client ACK IDs and ambiguous results outside the victim. Inject process kills at force, publication, checkpoint, backup, replay and during restart. Separately test controlled power failure, delayed or partitioned replica, catch-up, full disk, and fenced promotion under steady and overload rates. Track send/write/flush/apply bytes and heartbeat age with clock error, peak and catch-up lag, RPO, detection, fence, election/manual intervention, reconnect, first correct read/write and time to 95% prior throughput. Verify every required ACK and atomic transfer, timeline, backup restore and absence of two writers. |

For a causal comparison toggle one feature at a time on Krait. Include
writer admission, group eligibility, directory pinning, summaries, vector
kernels, WAL format, recovery indexing and reactor scheduling. A cheaper
transaction that merely pushes work past the measurement interval fails
the efficiency test.
