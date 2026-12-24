# rightkit-notch-settings

The settings of a Windows notch app: what the settings file holds, which values it accepts, what is
written, the rules between values and the copy the running app reads.

A host implements [`Host`] with its generated defaults, its switch table, its file and schema names,
its language type and its Win32 report, then uses `PillSettings<ThatHost>`. `live_functions!` gives
the host's module the accessors of the published copy.

The crate is empty on platforms other than Windows.

The keys, limits and written form of the file are a format: change them only with a schema version.
