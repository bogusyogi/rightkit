//go:build !unix

package e2e

import "testing"

type Browser struct{}

type Page struct{}

func ChromePath() string { return "" }

func LaunchBrowser(t testing.TB) *Browser {
	t.Helper()
	t.Skip("the web client is driven through Chromium's debugging pipe, which needs a Unix host")
	return nil
}

func (b *Browser) NewPage(headers map[string]string) *Page { return nil }

func (p *Page) Goto(url string) {}

func (p *Page) Reload() {}

func (p *Page) Evaluate(expression string) (any, error) { return nil, nil }

func (p *Page) EvaluateString(expression string) string { return "" }

func (p *Page) URL() string { return "" }

func (p *Page) Close() {}
