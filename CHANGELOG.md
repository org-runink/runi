# Changelog

What changed in each release of `github.com/org-runink/runi`, newest first. A
change that can break a caller is listed under **Breaking** and says what to
do about it. The compatibility promise these entries are measured against is
in the README, under [Compatibility](README.md#compatibility).

Releases before the first entry here are listed only as tags; their commit
messages are the record.

## Unreleased

- **New package `barn/opensearch`**: keep an OpenSearch index in step with a barn table. It reads the table's change feed and writes it with the `_bulk` API, using the standard library alone. Every document carries an external version derived from its commit position, so replaying is safe; a batch that OpenSearch refuses for good fails the pass instead of being skipped, and the cursor stays put. The cursor can live in a barn table. Tested against OpenSearch 2.19.8.
- **New module `barn/otel`** (`github.com/org-runink/runi/barn/otel`): OpenTelemetry traces and metrics for barn, wrapping the object store and the table, with a counter of commit conflicts. It is a separate Go module because it depends on the OpenTelemetry API; the `runi` module itself still has no dependencies. Requires Go 1.24. Tag it as `barn/otel/vX.Y.Z`.
- **Fixed: `barn/changes.go` was marked `LicenseRef-Runink-Proprietary`** in a repository that is Apache-2.0. It carries the same `Apache-2.0` identifier as the other files now. No code change.
- **New package `ingress`**: parse PROXY protocol v1 and v2, trust forwarding headers only from listed proxies, and keep the resulting evidence in a hash chain built on `chain`.

## v1.1.2 — 2026-11-27

### Fixed

- **`runi/toon`: a quoted key decodes to its unquoted text.** `"1": x` used
  to read back as a key that still held the quote characters; it now reads
  as the key `1`, with the JSON escapes applied, as the TOON spec says. A
  quoted key may hold a colon, a bracket or a space, and a quoted tabular
  field name decodes the same way. A quoted key that never closes, or has
  text between its closing quote and the colon or `[`, is a syntax error.
  No exported API changes, and unquoted keys read exactly as before.
- **`runi/toon`: a `json` tag name outside `encoding/json`'s grammar now
  follows `encoding/json` on every toolchain.** Go 1.27 builds
  `encoding/json` on its v2 core by default, which reads a tag name such as
  `bad\name` differently from the v1 rule this package copied, so `Encode`
  and `Decode` could disagree with a JSON round trip for such a field. A
  struct with a `json` tag name `encoding/json` rejects is now handed to
  `encoding/json`, whose answer is the contract. Valid tag names, `toon`
  tags and untagged fields take the fast path exactly as before. No
  exported API changes.

## v1.1.1 — 2026-10-30

### Fixed

- **`runi/barn`: reads find the head without listing the log.**

## v1.1.0 — 2026-10-29

### Added

- **`runi/toml`, a TOML v1.0.0 reader.** `Unmarshal`, `Decode` and `Parse`
  read a document into structs (`toml:"name"` tags, case-sensitive), maps,
  slices, the basic types and `time.Time`, with `LocalDate`, `LocalTime` and
  `LocalDateTime` for the zone-less kinds. A `Decoder` with
  `DisallowUnknownFields` refuses keys the destination has no field for,
  reporting each one. Every error carries the key path, with array indexes,
  and the line and column. Reading only; it does not write TOML.

## v1.0.0 — 2026-10-15

The first stable release. From here on, within v1, the exported API of every
package stays, what `barn`, `toon` and `avro` wrote stays readable, and the
module keeps zero dependencies. The promise and what it does not cover are
in the README, under [Compatibility](README.md#compatibility).

Before the freeze, every exported name in the module was audited for anything
that would be expensive to keep forever. What changed as a result is below;
everything else is v0.9.2 unchanged.

### Breaking

- **`barn.Store`: `Put` takes the data, and `Get` reports a missing key.**
  `Put(ctx, key, r io.Reader, size int64, contentType string)` is now
  `Put(ctx, key string, data []byte)`, the same shape as `PutIfAbsent`, and
  `Get` must return an error wrapping the new `barn.ErrNotFound` for a key
  that does not exist. A Store implementation changes those two methods; the
  `Store` doc now states every method's full contract. barn uses the
  distinction: a missing checkpoint hint still falls back to the log, but
  any other error while reading checkpoints is now returned instead of
  silently replaying the whole log. `MemStore`'s test hooks
  (`FailPutIfAbsent`, `Overwrite`, `Len`) are no longer exported, and a zero
  `MemStore{}` is ready to use.
- **`budget.New(plan, now)` is `budget.New(plan, opts ...Option)`.** Pass a
  clock with `budget.WithClock(now)`; `New(plan, nil)` becomes `New(plan)`.
- **`toon.Strict` is `toon.DecodeStrict`**, matching `salvage.DecodeStrict`.
- **`rate.NewWindow` returns `*Window`.** A `Window` shares its buffer with any
  copy, so it is handed out as a pointer, as `throttle.NewCooldown` is.
- **`sustain.NofM`: `N()` and `M()` are `Need()` and `Size()`**, and `MaxM` is
  `MaxSize`, so `N()` means a sample count everywhere in the module.
- **`drift.EWMAHalfLife` is `drift.NewEWMAHalfLife`**, like every other
  constructor.
- **`throttle.Budget` and `NewBudget` are `Quota` and `NewQuota`**, so they
  are not confused with the `budget` package.
- **`memo.Hash` keys change for unsigned integers and for unlisted types.**
  Unsigned integers are now type-tagged like every other part; untagged,
  `Hash(uint64(0x7a7a7a7a7a7a7a7a))` equalled eight `nil` parts. Types `Hash`
  does not list (structs, pointers, named types) are now hashed by their
  contents instead of their `%T|%v` text, so a pointer, or a struct holding
  one, no longer hashes by address and can hit the cache. Keys of every other
  listed type are unchanged, and are now promised stable for all of v1.

### Added

- **`ErrInvalid` in every package that rejects arguments.** arimax, avro,
  budget, season, stats and toon join drift, rate, sustain, throttle and
  tree: every bad-argument error matches it with `errors.Is`. arimax also
  exports `ErrTooShort`, `ErrNoFutureX` and `ErrNotFitted`.
- **`stats.NewStandardiser` and `stats.NewMinMaxScaler`** rebuild a fitted
  scaler from stored fields. The docs said a decoded scaler could be reused;
  it could not, because fittedness is not visible in the fields (a min-max
  fit of an all-zero column is the zero value).
- **`tree.Metric.String`.**

### Changed

- **Zero values.** `avro.Encoder{}` and `barn.MemStore{}` are ready to use,
  and `bm25.Index{}` is an empty index whose `Search` returns nil. The types
  whose zero value is not usable now say so.
- **`arimax.Model.Forecast` on a model not built by `Fit`** returns
  `ErrNotFitted` instead of zeros.
- **`avro.WriteOCF` allocates once per call instead of four times.**
- **`toon` reads a document's own indentation unit.** A level was fixed at two
  spaces, so a document indented with three or four was refused although it
  describes exactly one tree. The shallowest line now sets the zero — so a
  block indented as a whole reads as the tree its unshifted text would — and
  the unit is the first step the document makes. CONSISTENCY IS NOT RELAXED:
  every later indent must be a multiple of that unit, so a document that steps
  4 and then 6 is still refused, and a child more than one level below its
  parent still has nothing to belong to. Tabs are still refused; this widens
  how many SPACES make a level, not what counts as indentation.
- **`toon` honours a `toon` struct tag when there is no `json` tag.** Field
  mapping follows `encoding/json`, and a struct tagged only for TOON therefore
  decoded by Go FIELD NAME: `CurrentThought string `toon:"current_thought"``
  looked for "CurrentThought", never found "current_thought", left the field
  zero and raised no error. Such a struct now maps by its declared name.
  `json` still wins when both tags are present, and an empty `json:""` is
  deliberate and does not fall through, so anything that already round-trips
  as JSON is untouched. **This changes what such a struct decodes to** — from
  nothing to the intended value — which is a correction, but it is a change.

### Documentation

- The `stats` package doc shows on pkg.go.dev again (a blank line had
  detached it), and its example compiles.
- Docs no longer name unexported helpers or settings that do not exist, and
  `memo.Hash` lists exactly which types it supports and what it promises.

## v0.9.2 — 2026-10-14

Tagged from the release notes first written for v1.0.0, before the API freeze
above. It carries everything since v0.8.0: five new packages (`drift`, `rate`,
`tree`, `sustain` and `throttle`), and one change that breaks callers:
`tablelog` is now `barn`.

### Breaking

- **`tablelog` is now `barn`.** The import path is
  `github.com/org-runink/runi/barn`, the package name is `barn`, and error
  messages start `barn:`. Rename the import and the identifier; nothing else
  in the API changed. **Tables already on disk are unaffected:** the schemas
  written into new files say `org.runink.store.barn` where they used to say
  `org.runink.store.tablelog`, but files are decoded by field position and the
  stored schema is not compared, so a table written by v0.8.0 opens, reads,
  time-travels and accepts writes. `TestTablesWrittenAsTablelogStillOpen`
  rewrites every file of a table the way v0.8.0 wrote it and checks all four.

### Added

- **New package `throttle`**: caps on how often something acts. `Bucket`
  (a token bucket kept as GCRA in integer nanoseconds), `Budget` (N per
  fixed window), `Cooldown` (each key at most once per period, expired keys
  dropped as it goes), `Backoff` (full and decorrelated jitter from a
  caller-seeded source) and `Breaker` (closed, open, half-open). Every
  timed call takes the caller's timestamp; a time earlier than the latest
  is treated as the latest, so time never runs backwards. No allocation on
  the hot paths.
- **New package `sustain`**: keeps a threshold decision on a noisy series
  from flapping. `Hysteresis` (separate set and clear levels, optional
  minimum dwell), `Debounce` (on- and off-delays by time and by readings),
  `NofM` (N of the last M readings, M ≤ 64), `Band` (ordered levels with a
  deadband on every edge) and `Slew` (a rate limit on an output). Each takes
  the reading's own timestamp, skips non-finite and out-of-order readings,
  and allocates nothing per update.
- **New package `tree`**: subtree sums and maxima of a hierarchy, kept
  current as single nodes change. `Set` updates every ancestor in O(depth)
  with no allocation; `Sum` and `Max` answer in O(1); `TopK` names the
  heaviest descendants by own value or by subtree sum; `Move` refuses to make
  a node its own ancestor; `Snapshot` and `Diff` report what appeared,
  disappeared or moved between two polls. Sums use compensated summation,
  held by a test against exact sums over a million updates.
- **New package `rate`**: cumulative counters into per-interval rates.
  `Counter` handles a counter of any width from 1 to 64 bits, unwrapping a
  wrap and treating a reset as a new baseline (the rule between the two is a
  documented heuristic); `Window` keeps min and max over the last n values in
  O(1) amortised; `Peak` the largest value and when; `Intervals` the gaps
  between readings, summed exactly in 128 bits. No allocation per update.
- **New package `drift`**: change detection on a stream of readings, one value
  at a time, with no allocation. `Welford` (running mean and variance,
  mergeable), `EWMA`, `EWMAChart`, two-sided tabular `CUSUM` with an estimate
  of when the shift began, `PageHinkley`, and `Decayed`, which turns a
  cumulative counter read at irregular times into a decayed rate. Defaults are
  the textbook values, and tests check their false-alarm rates against the
  textbook's.
- **`toon.EncodeWith` and `toon.Options`.** The delimiter can be a comma (the
  default), a tab or a pipe, declared in each array header the way the TOON
  spec does (`rows[2\t]{id\tnote}:`). A value is quoted only when it contains
  the active delimiter, so under tab, prose with commas needs no quotes.
- **`toon.Decode` reads every delimiter**, header by header, and the spec's
  keyless root array (`[3]: a,b,c`, `[2]{id,name}:`). `Encode` still writes a
  top-level list under the key `items`.
- **`stats.Slope`**, the least-squares slope of a series against its index:
  `Trend(y).Slope` bit for bit, without the residual pass and t-distribution
  tail `Trend` spends most of its time on. About 3× faster than `Trend` at 365
  points; use `Trend` when the slope has to be tested.

### Changed

- **`memo.Store` misses allocate once instead of six times.** The recency
  order is a list threaded through the entries rather than a
  `container/list` (which cost an element and an interface box per store),
  a full store reuses the struct of the entry it evicts, and the channel that
  wakes coalesced callers is made only when a caller actually waits. A miss
  at capacity went from about 690 ns, 6 allocations and 336 B to about 355 ns,
  1 allocation and 48 B; hits still allocate nothing. Behaviour is unchanged
  and pinned by the existing LRU, capacity and single-flight tests;
  `TestAllocationBudgets` pins the allocations.
- **`stats.Quantile` and `stats.Median` allocate at most once.** They no longer
  go through `Quantiles`: a column of up to 32 values is ordered on the stack
  (no allocation), a longer one is copied once and only the order statistics
  the quantile reads are put in place. The median of three values went from
  3 allocations and about 100 ns to none and about 20 ns. Results are those of
  `Quantiles`, held to it by a test.
- **`toon` no longer goes through JSON.** Structs, maps, slices, pointers and
  scalars are converted directly, in both directions, under `encoding/json`'s
  naming rules and with its errors. Types with their own JSON or text
  marshalling (`time.Time`), embedded structs, and the `,string` and
  `,omitzero` options are still handed to `encoding/json`. On 2,000 rows,
  decoding into structs makes 12.8k allocations instead of 86k and decoding
  into a map 12k instead of 50k (both pinned by `TestAllocationBudgets`).
- **`toon` writes `-0` as `0`**, the spec's canonical form. Every other float
  is written with the same digits as before.
- **Faster, with the same results:** `barn` commits no longer re-list the whole
  log and reads no longer pay for a compressor per file; `salvage` decodes a
  reply in one pass; `bm25` builds its index in one pass per token and no longer
  allocates a map per document a query touches; `stats` fits `Trend` in two
  passes and `Pearson` in one, and ranks `Spearman` without a rank column;
  `season`'s `Classical`, `Decompose` and outlier filter do less work for
  bit-identical output. Each commit message records its profile and figures.

### Fixed

- **`bm25.Search` no longer allocates more than v0.8.0 for wide queries.**
  Each result's `Terms` map was made with room for every query term, and a
  map that large costs several allocations where the two or three terms a
  document matches fit in a small one. A 20-term query returning every
  result (k = 0) over 100 documents went from 472 allocations on v0.8.0 to
  537 on main; it is now 345, with scores unchanged to the bit.
  `TestExplainIsSizedByTheDocument` pins it.
- **`season.Decompose` kept a season's sharp features and stopped inventing
  breaks.** Before the season was fitted, each point was checked against its
  neighbours in time, so a feature that recurs every cycle -- a two-day
  weekend dip in a weekly series -- was replaced as an outlier every week, and
  the fitted season lost its most distinctive shape (on a clean series with a
  weekend dip of -12 and -13, a season of -1.7 and -3.6, and residuals of about
  -12 on those days). Points are now checked against the same phase in the
  neighbouring cycles, which keeps a recurring feature and still removes a
  one-off spike. Separately, the first-pass trend line was a least-squares fit,
  which takes part of the season and is tilted by a spike; on a clean series
  the error left a small ripple that the break search paid to explain with
  changepoints that do not exist (`[7 14 21]` on a straight trend). It is now a
  seasonal Theil–Sen line: the median of differences one period apart, which a
  season cancels exactly and a spike barely moves. Both clean series now
  decompose exactly, with no changepoints; the spike and outlier tests are
  unchanged and pass. The cost is within measurement noise.
- **`barn` orders the live file set by commit version, not by the clock.** File
  names start with a creation timestamp, and ordering by name could put two
  files from the same microsecond in the wrong order, which surfaced as a
  merge returning rows in the wrong order on Windows.
- **`stats.Pearson`** returns NaN for a constant column whose mean is not
  exactly representable, as documented; it used to correlate the rounding
  residue and report a confident 1. Columns of very large or very small
  magnitude (around 1e152 or 1e-157) no longer overflow or underflow.
- **`stats.Spearman`** ranks -0 and +0 as equal and places every NaN above every
  number; the radix sort used to rank the two zeroes apart and put a negative
  NaN below negative infinity.
- **Go 1.24 is really supported.** `go.mod` said `go 1.25`, which a 1.24
  toolchain refuses; CI's 1.24 jobs passed only because the go command quietly
  downloaded 1.25. `go.mod` now says `go 1.24`, every test passes on go1.24.0,
  and CI pins the toolchain the matrix names. Go 1.26 joins the matrix.
- Four test comments credited a defect to an internal product; they now say
  what the defect was and not who found it.

## v0.8.0

Recorded after the fact; v0.8.0 shipped without a changelog.

### Changed

- **`salvage.DecodeOne` refuses a second top-level value after a stray
  closing bracket.** For text such as `{"a":1}] [{"b":2}]`, v0.7.1 returned
  the first value with no error; v0.8.0 returns `ErrAmbiguous`, as it does for
  any reply from which more than one value decodes. A caller relying on the
  first value being taken should use `salvage.Decode`.

## Earlier releases

v0.1.0 to v0.8.0 are tagged in this repository. Their changes are in the
commit history between tags (`git log v0.7.2..v0.8.0`, for example).
