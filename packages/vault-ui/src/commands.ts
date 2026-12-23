/**
 * Every command the clients of this package send, as one union: a host types its transport with it, so the window can ask
 * the engine for nothing else. A new client's commands are added here.
 */
import type { AgentCommand } from "./agents.js";
import type { BrowserCommand } from "./browsers.js";
import type { DefaultsCommand } from "./defaults.js";
import type { DoctorCommand } from "./engineCheck.js";
import type { EventsCommand } from "./events.js";
import type { GeneratorCommand, KeptCommand } from "./generated.js";
import type { HealthCommand } from "./health.js";
import type { TrashCommand } from "./items.js";
import type { MigrationCommand } from "./migration.js";
import type { OwnerCommand } from "./owner.js";
import type { RecordCommand } from "./records.js";
import type { BackupCommand, RecoveryCommand } from "./recovery.js";
import type { SearchCommand } from "./search.js";
import type { SyncCommand } from "./sync.js";
import type { TemplateCommand } from "./templates.js";
import type { TravelCommand } from "./travel.js";
import type { VaultCommand } from "./vault.js";
import type { WorkloadCommand } from "./workloads.js";

export type EngineCommand =
  | AgentCommand | BackupCommand | BrowserCommand | DefaultsCommand | DoctorCommand | EventsCommand | GeneratorCommand
  | HealthCommand | KeptCommand | MigrationCommand | OwnerCommand | RecordCommand | RecoveryCommand | SearchCommand
  | SyncCommand | TemplateCommand | TrashCommand | TravelCommand | VaultCommand | WorkloadCommand;
