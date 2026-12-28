//! `lt-runner score-traces` out of process, against one loopback stub that plays the LightTrack API
//! (traces, screens, scores, prices), the screening model and the judge.

#[path = "../stub/mod.rs"]
mod stub;

mod doors;
mod stages;
mod world;
