//! coach-core: everything that *thinks*, nothing that does I/O.
//!
//!   accept   - finds the green ACCEPT button of the match-found window in a screenshot
//!   dataset  - the public-data snapshot (win rates, matchups, item popularity, benchmarks) and its safety checks
//!   live     - turns Dota's Game State Integration JSON into a typed `Live` value
//!   reco     - the recommender: pick/ban suggestions with reasons, item plan, benchmarks, team composition
//!   rules    - game timers (runes, Tormentor, neutral tiers) with the patch and source each number comes from
//!   view     - builds the single JSON snapshot the screens draw (no game logic lives in the UI)
//!
//! Keeping this free of networking and windows means every number the overlay shows can be unit-tested.

pub mod accept;
pub mod dataset;
pub mod live;
pub mod reco;
pub mod rules;
pub mod view;
