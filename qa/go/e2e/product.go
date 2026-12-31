package e2e

type Product struct {
	Name                 string
	Vendor               string
	BinaryName           string
	RootMarker           string
	TempPrefix           string
	BinaryVariable       string
	TargetDirVariable    string
	KeyVariable          string
	AccountsVariable     string
	ThrowawayVariable    string
	UserVariable         string
	ChromeVariable       string
	SharedDaemonVariable string
	RouteFile            string
	RouteProvider        string
	RouteDisplayName     string
	RouteBaseURL         string
	Model                string
	StubModel            string
	TrustStore           string
	TrustCommand         string
	TrustQuestion        string
	TrustConfirmation    string
	StateUnavailable     string
	TesterName           string
	TesterState          string
}

var product Product

func Current() Product {
	return product
}

func Configure(value Product) {
	product = value
}

func (p Product) ModelRoute() string {
	return p.RouteProvider + "::" + p.Model
}

func (p Product) RouteTOML() string {
	return "[provider-routes." + p.RouteProvider + "]\n" +
		"display-name = \"" + p.RouteDisplayName + "\"\n" +
		"base-url = \"" + p.RouteBaseURL + "\"\n" +
		"model = \"" + p.Model + "\"\n" +
		"api-key-required = true\n" +
		"api-key-env = \"" + p.KeyVariable + "\"\n"
}

func (p Product) trustLine() string {
	return p.BinaryName + " " + p.TrustCommand
}
