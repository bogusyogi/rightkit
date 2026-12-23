package agentkit

func WrapIsolated(isolation *Isolation, argv []string) []string {
	return wrapIsolated(isolation, argv)
}

func PrepareIsolation(isolation *Isolation) error {
	return prepareIsolation(isolation)
}
