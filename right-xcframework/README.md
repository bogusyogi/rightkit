# right-xcframework

Builds an app's Rust library for iPhones into an `.xcframework`, and says whether a committed one is still made from today's sources.

```sh
go run github.com/bogusyogi/rightkit/right-xcframework@COMMIT --check ios/core.json
go run github.com/bogusyogi/rightkit/right-xcframework@COMMIT ios/core.json
```

The first is a check for preflight and compiles nothing. The second compiles, so it runs as a step in the app's `.gate.toml`.

The settings file names the `crate`, its `package` and `features`, the `targets`, the framework (`out`), the `headers` and those a dependency ships (`dependencyHeaders`), the functions the library must offer (`requireSymbols`), the `sources` whose hash goes into the framework, and `receipt`: the file inside the framework that holds it. Names start from `root`.
