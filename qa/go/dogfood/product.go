package dogfood

import "regexp"

type Product struct {
	Name                    string
	Vendor                  string
	MacAppBundle            string
	MacInstalledEngine      string
	ProcessPatterns         []string
	ExecutableVariable      string
	KeyVariable             string
	KeyPattern              *regexp.Regexp
	KeychainVariable        string
	DaemonURLVariable       string
	DaemonTokenVariable     string
	OffMarkers              []string
	ContractPath            string
	ContractFallbackPath    string
	InventoryCommand        string
	SourceUnavailableReport string
	CaseCount               int
	StaleCaseCount          int
	AmendmentCount          int
	AmendmentRange          string
	Mac                     MacReport
	Membrane                MembraneReport
	Provider                ProviderCases
}

type MacReport struct {
	SmokeCases       []string
	DaemonCell       string
	DaemonCase       string
	DaemonJourneys   []string
	HumanCell        string
	HumanCase        string
	PipeCell         string
	PipeCase         string
	PTYCell          string
	PTYCase          string
	TUICell          string
	TUIJourney       string
	TUIPrefixes      []string
	Unsupported      []MacMatrixRow
	GateCase         string
	SweepJourney     string
	Counter          string
	Tier             string
	TrustPrefix      string
	StandingProblems []string
	InventoryReport  string
	Issues           string
}

type MembraneReport struct {
	Field              string
	BoundMode          string
	Unanswered         string
	NotJSON            string
	NoRecord           string
	WrongBoundMode     string
	MissingFields      string
	BoundWitness       string
	UnknownUnboundMode string
	NoNote             string
	UnboundWitness     string
}

type ProviderCases struct {
	WorkspaceDir    string
	RuntimeSnapshot string
	RecallTool      string
	SearchTool      string
	ReadTool        string
	RecallEnvelope  string
	RecallTargets   []string
	CasePrefix      string
	DonePrefix      string
	UsefulAnswer    [][]string
	ContextBlock    *regexp.Regexp
	CaseIDShape     *regexp.Regexp
	RetentionMarker string
}

var product Product

func Configure(value Product) {
	product = value
}
