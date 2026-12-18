/// The identity of one immutable analysis state.
///
/// Every snapshot carries the stamp it observed. A worker returns it with its
/// result so the server can decide whether the answer still describes the
/// current world before it responds or stores a cache entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnalysisStamp {
    /// The host revision the snapshot observed.
    pub revision: u64,
    /// The project-model generation the snapshot observed.
    pub project_generation: u64,
    /// The generation of the view database the snapshot read.
    pub view_generation: u64,
    /// The view the snapshot belongs to.
    pub view: usize,
}
