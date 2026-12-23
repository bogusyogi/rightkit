# Plugin installation

One Go module, `plugin-install`, registers a product's agent plugin with every coding harness on a computer, reads back what each harness recorded, and removes the product's own earlier registrations. It was cut out of Legion's updater, where macOS and Windows installs had used it. Go products import the package. Other products build `cmd/right-plugin` and run it.

The product ships its plugin: a payload folder with the marketplace files, and the plugin in it. `right-ax` (the Go module in `ax/`) creates and checks those files. This module never rewrites a hook file, so `args`, `if` filters and `commandWindows` reach the harness as shipped.

## Product description

The fields are in `plugin-install/product.go`; the command reads the same names from a JSON file and refuses a field it does not know.

```json
{
  "id": "pulse",
  "displayName": "Pulse",
  "claudeMarketplace": "pulse",
  "codexMarketplace": "pulse",
  "harnesses": ["claude-code", "codex", "muse"],
  "oldPlugins": [{ "plugin": "pulse@right-suite" }],
  "oldHooks": [{ "harness": "codex", "contains": ["/pulse", "chat-hook"] }]
}
```

Each product has marketplace names of its own. A harness keeps one folder for a name, so two products under one name would replace each other. A name that is registered for another folder with plugins of others in it, or from an address, is refused, and never removed.

The payload folder holds:

- `.claude-plugin/marketplace.json` and `.agents/plugins/marketplace.json`. A name or plugin that does not match the description stops the whole run;
- `plugin/` (or `pluginFolder`) with `.claude-plugin/plugin.json` and `.codex-plugin/plugin.json`. The version is read from the first.

Keep the payload at one path that stays the same across releases. Claude Code reads the plugin from that folder. An update changes the folder and runs `refresh`; a rollback does the same.

## Order of work

1. Take the lock that all products share.
2. Register through the harness's own command.
3. Read the harness's own files back. An exit code of 0 alone is not success.
4. Remove the earlier registrations: `oldPlugins` in every scope Claude Code recorded, user and project, and the matching commands in `~/.claude/settings.json` and `~/.codex/hooks.json`. Each edited file gets a backup beside it.

Earlier registrations stay when step 3 fails and while the new plugin is switched off in Claude Code. In Codex they also stay until the user has approved every hook of the new plugin, because Codex does not run a plugin's hooks before that. The step then reads `waiting`; run the command again after the approval. Nothing here approves a hook. A hook definition this module cannot read counts as not approved; in `.codex-plugin/plugin.json`, `hooks` is a file or a list of files.

A group that becomes empty in `~/.codex/hooks.json` stays there. Codex keeps approvals by position, and removing the group would cost other programs theirs. For the same reason an old hook that has another program's hook behind it in one group is left and reported; so is a hook of the product itself that starts nothing any more (`stray` with `blocked`).

With `removeMarketplace` an old marketplace goes too, unless it offers another plugin or another plugin came from it. Removing a marketplace uninstalls everything that came from it.

One part of `contains`, four characters or longer, must hold the product's `id`. A command matches when it ends with `suffix` and holds every one of `contains`; case and the kind of slash do not matter. Write enough of the path that no other program matches: `/gate` is also in `/gateway`.

A hook file that cannot be parsed, for example one with comments, is left alone and reported: an install then ends as `registered`, an uninstall as `complete` with a line in `problems`. `hookLauncher`, for the harnesses that take hooks from a file of theirs, has a file name that holds the `id`.

## Command

```
right-plugin assemble --spec FILE --source DIR --out DIR [--version VER] [--platform OS]
right-plugin install|refresh|repair|uninstall|status --product FILE --current DIR
             [--client ID[,ID]] [--profile DIR]... [--find-profiles] [--home DIR] [--confirm]
```

`assemble` builds one universal multi-harness plugin bundle (`plugin/` plus `.claude-plugin/marketplace.json` and `.agents/plugins/marketplace.json`) from a `right-plugin-bundle` JSON spec: copying declared assets, wiring root `hooks.json` for Antigravity and `hooks/claude-hooks.json` for Claude Code (avoiding `hooks/hooks.json` warnings), projecting Claude markdown agents into Antigravity `agents/*.md`, normalizing `.antigravity-plugin/plugin.json`, flattening `.muse-plugin/plugin.json` skill paths when requested, and generating vendor-neutral root `plugin.json` (`agent-plugins.org` 1.0.0 with `extensions.com.openai`).

Without `--confirm` registration operations print the plan and change nothing. `--profile` names another Claude Code configuration folder and `--find-profiles` looks for them under the home folder.

It prints one JSON object on stdout: `schemaVersion` 1, `kind` `right-plugin`, `product`, `version`, `operation`, `confirmed`, `status`, `steps`, `hosts`, `problems` and `profiles`. Each profile has its own `dir`, `status`, `steps`, `hosts` and `problems`. In `hosts`, `state` is `current`, `stale`, `absent`, `not-detected`, `unmanaged` or `unreadable`, `approval` is `pending` or `approved` for Codex, `disabled` is a plugin that is switched off in Claude Code, and `old` lists earlier registrations that remain.

| Exit | `status` | Meaning |
|---|---|---|
| 0 | `planned`, `complete` | Planned, or everything that could be registered was, and read back. Read `hosts` for the rest: a harness whose program is not on PATH is skipped and stays `absent`, and hooks can wait for approval in Codex. |
| 1 | `failed` | A registration is not in place, or an uninstall left something. |
| 2 | none | The arguments or the description are wrong. Nothing was done. |
| 3 | `registered` | Registered and read back; an earlier registration is still there. `problems` names it. |

`status` always reads `complete` and exits 0; the answer is in `hosts`. A plan shows a step that would be refused as `failed` and still exits 0.

A profile whose folder does not exist has the status `missing` and does not change the exit code.

## Limits

- Codex records a hash with each approval. This module checks that the approval exists, not that its hash fits a hook that changed later.
- Cursor and Devin have no registration command that was checked, so they are reported and left alone.
- Muse reads Claude Code's plugins and needs no registration of its own.
- An old marketplace that is kept because others use it is not listed.
- An old plugin at managed scope cannot be removed here, so every run reports it.
- A plugin that reads back is one the harness has recorded. Whether its hook program starts is for the product to test.
- A harness that writes its settings in the moment between the last check and the replacement loses that write; the backup holds the state before.
