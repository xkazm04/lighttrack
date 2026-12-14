//! Arguments of the calibration verbs that are too wide to sit inline in their enum.

#[derive(clap::Args)]
pub(crate) struct SprintArgs {
    /// The benchmark whose latest comparison is labelled.
    #[arg(long, required_unless_present = "resume")]
    pub(crate) benchmark: Option<String>,
    /// Who is answering. Taken from the session on `--resume`.
    #[arg(long, required_unless_present = "resume")]
    pub(crate) labeler: Option<String>,
    /// A matrix id, or `latest` (the default).
    #[arg(long)]
    pub(crate) matrix: Option<String>,
    /// Most cells to ask about: half from the cells the judge failed, half from those it passed.
    #[arg(long)]
    pub(crate) budget: Option<u32>,
    /// Measure one rubric dimension. Gates read the overall verdict, never a dimension.
    #[arg(long)]
    pub(crate) dimension: Option<String>,
    /// The pass line of a `--dimension` session (default 0.7).
    #[arg(long, requires = "dimension")]
    pub(crate) threshold: Option<f64>,
    #[arg(long)]
    pub(crate) project: Option<String>,
    /// Continue a session that was quit: the same queue, from the first unanswered item.
    #[arg(long, conflicts_with_all = ["benchmark", "matrix", "budget", "dimension", "show_judge"])]
    pub(crate) resume: Option<String>,
    /// Show the judge's verdict with each item. Prints kappa at the end and never writes a
    /// calibration: an answer given after reading the verdict measures agreement with it.
    #[arg(long)]
    pub(crate) show_judge: bool,
}
