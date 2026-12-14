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

#[derive(clap::Args)]
pub(crate) struct ForgeArgs {
    /// The rubric whose labelled verdicts are split. Starts a new split.
    #[arg(long, required_unless_present = "split", requires = "judge")]
    pub(crate) rubric: Option<String>,
    /// The judge, as `[provider/]model`.
    #[arg(long, required_unless_present = "split", requires = "rubric")]
    pub(crate) judge: Option<String>,
    /// Only this benchmark's labelled cells.
    #[arg(long, requires = "rubric")]
    pub(crate) benchmark: Option<String>,
    /// Pass lines to try on the train half, comma-separated (default 0.50 to 0.95 by 0.05).
    #[arg(long, value_delimiter = ',')]
    pub(crate) thresholds: Vec<f64>,
    #[arg(long)]
    pub(crate) project: Option<String>,
    /// An existing split: show it, try more thresholds on it, unseal it or accept it.
    #[arg(long, conflicts_with_all = ["rubric", "judge", "benchmark"])]
    pub(crate) split: Option<String>,
    /// Read the sealed half for one trial. Once per split.
    #[arg(long, requires_all = ["split", "trial"], conflicts_with = "thresholds")]
    pub(crate) unseal: bool,
    /// The train-half trial to read on the sealed half.
    #[arg(long, requires = "unseal")]
    pub(crate) trial: Option<String>,
    /// Mint the rubric version a `better` threshold earned. Needs the admin key.
    #[arg(long, requires = "split", conflicts_with_all = ["unseal", "thresholds"])]
    pub(crate) accept: bool,
}
