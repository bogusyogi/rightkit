# plugin-install

Registers a product's agent plugin with Claude Code, Codex, Muse, Antigravity, Pi, Grok Build and CodeRight, reads the result back, and removes the product's earlier registrations. The contract, the product description, the JSON report and the exit codes are in [`docs/PLUGIN-INSTALL.md`](../docs/PLUGIN-INSTALL.md).

```go
env := plugininstall.NewOSHostEnv(product, home, current)
result, err := plugininstall.RunHostOperation(product.Hosts(), env, plugininstall.OpInstall, plugininstall.HostOperationOptions{Confirm: true})
```

Build and test it with `gate build . --workspace plugin-install-go`.

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT).
