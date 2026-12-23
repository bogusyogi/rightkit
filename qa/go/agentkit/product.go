// Package agentkit runs headless agent lanes and records their spend, resource
// use, write roots and merge receipts.
package agentkit

// Product is what a consumer declares once, through Configure, before any call.
type Product struct {
	// BinaryName selects the product's own processes in a resource sample.
	BinaryName string
	// StateDirs are the directories under the user data directory that an
	// isolated lane replaces with its own.
	StateDirs []string
	// ConfigDir is the directory under the data directory, slash separated,
	// that receives config.toml with the lane's write fence.
	ConfigDir   string
	FenceHeader string
	// ProjectDir receives a copy of RouterSource as config.toml before a lane.
	ProjectDir   string
	RouterSource string
	// KeyVariables are looked up in order; the key is forwarded under the first.
	KeyVariables []string
	// RunArguments start a headless run; ToolsetFlag names the toolset.
	RunArguments []string
	ToolsetFlag  string
	// Models maps a lane's model name to a model id, routed as RoutePrefix+name.
	Models       map[string]string
	RoutePrefix  string
	DefaultModel string
	Toolsets     map[string]string

	BudgetVariable string
	TurnsVariable  string
	DefaultBudget  float64
	DefaultTurns   int

	// Paths below are slash separated and relative to the repository root.
	PromptsDir   string
	LanesDir     string
	OwnerChanges string
	JourneysDir  string
	// PythonJourneys holds one %s for the lane name.
	PythonJourneys  string
	ReportsPrefix   string
	HarnessPrefixes []string
}

var product Product

// Configure declares the consuming product.
func Configure(value Product) {
	product = value
}
