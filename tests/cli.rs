//! CLI integration tests through the built `r-engine` binary: process guards, profiling pass isolation, what-if comparisons, a harness's calls to its host
//! and its reads of the machine's clock, client profiles in a batch, and the reflection database a run reads.
//! Merged into one binary so all subprocess tests compile once and run concurrently under one libtest harness.

#[path = "cli/process_guards.rs"]
mod process_guards;

#[path = "cli/profile_passes.rs"]
mod profile_passes;

#[path = "cli/what_if.rs"]
mod what_if;

#[path = "cli/client_profile.rs"]
mod client_profile;

#[path = "cli/host_call.rs"]
mod host_call;

#[path = "cli/host_elapsed.rs"]
mod host_elapsed;

#[path = "cli/harness_privacy.rs"]
mod harness_privacy;

#[path = "cli/reflection_database.rs"]
mod reflection_database;

#[path = "cli/studio_tests.rs"]
mod studio_tests;
