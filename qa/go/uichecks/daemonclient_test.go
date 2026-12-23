package uichecks

import (
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"testing"
)

// daemonClientRoot is the RightKit repository as seen from this package.
const daemonClientRoot = "../../.."

const (
	daemonCore       = "packages/agent-ui-core/src/"
	daemonComponents = "packages/agent-ui-components/src/"
	daemonSettings   = "packages/agent-ui-settings/src/"
	daemonHooks      = "packages/agent-ui-hooks/src/"
	daemonWorkbench  = "packages/agent-ui-workbench/src/"
	daemonCoding     = "crates/rightkit-agent-coding-tools/src/"
	daemonGenerated  = daemonCore + "lib/generated/daemon-openapi.ts"
	daemonStream     = daemonCore + "lib/daemon/messages-stream-readiness.ts"
)

var (
	daemonModules = []string{daemonCore + "lib/daemon.ts"}
	daemonTypes   = []string{daemonCore + "lib/types.ts"}
)

// daemonHelper is an exported daemon call and the operations of the generated client it must use.
type daemonHelper struct {
	name       string
	operations []string
}

// daemonWiring is source, read as one text, and the patterns it must hold.
type daemonWiring struct {
	rule     string
	files    []string
	patterns []string
}

var daemonHelpers = []daemonHelper{
	{"addMemory", []string{"postMemory"}},
	{"addPermissionRule", []string{"postSessionsByIdPermissionRules"}},
	{"addPersistentPermissionRule", []string{"postPermissionRules"}},
	{"addSpecTasks", []string{"postSpecsByIdTasks"}},
	{"analyzeSpec", []string{"postSpecsByIdAnalyze"}},
	{"answerQuestion", []string{"postSessionsByIdAnswerQuestion"}},
	{"bindSessionSpec", []string{"postSessionsByIdSpec"}},
	{"cancelToolInvocation", []string{"postToolInvocationsByIdCancel"}},
	{"checklistSpec", []string{"postSpecsByIdChecklist"}},
	{"clarifySpec", []string{"postSpecsByIdClarify"}},
	{"clearGoal", []string{"deleteSessionsByIdGoal"}},
	{"clearSessionSpec", []string{"deleteSessionsByIdSpec"}},
	{"compactSession", []string{"postSessionsByIdCompact"}},
	{"createDiagnosticsBundle", []string{"postDiagnosticsBundle"}},
	{"createExecutionWorkspace", []string{"postExecutionWorkspaces"}},
	{"createRecipeDeeplink", []string{"postRecipesByIdDeeplink"}},
	{"createSchedule", []string{"postSchedules"}},
	{"createSession", []string{"postSessions"}},
	{"createSkillOptimizationRun", []string{"postRuntimeSkilloptRuns"}},
	{"createSpec", []string{"postSpecs"}},
	{"decideLearningProposal", []string{"postRuntimeLearningByIdApprove", "postRuntimeLearningByIdReject"}},
	{"deleteExecutionNetworkProfile", []string{"deleteExecutionNetworkProfilesById"}},
	{"deleteMcpServer", []string{"deleteMcpServersByName"}},
	{"deletePermissionRule", []string{"deleteSessionsByIdPermissionRulesByIndex"}},
	{"deletePersistentPermissionRule", []string{"deletePermissionRulesByIndex"}},
	{"deleteSchedule", []string{"deleteSchedulesById"}},
	{"deleteSession", []string{"deleteSessionsById"}},
	{"deleteSettingsToolset", []string{"deleteSettingsToolsetsById"}},
	{"deleteSkill", []string{"deleteSkillsBySlug"}},
	{"deleteTeam", []string{"deleteTeamsByName"}},
	{"dismissNotification", []string{"postNotificationsByIdDismiss"}},
	{"doctorExecutionBackend", []string{"postExecutionBackendsByIdDoctor"}},
	{"downloadDiagnosticsBundle", []string{"getDiagnosticsBundlesById"}},
	{"editGoal", []string{"postSessionsByIdGoalEdit"}},
	{"executeCommand", []string{"postCommandsExecute"}},
	{"executeSkillOptimizationEpoch", []string{"postRuntimeSkilloptRunsByIdExecute"}},
	{"exportPermissionRules", []string{"getPermissionRulesExport"}},
	{"getArtifacts", []string{"getSessionsByIdRuntimeArtifacts"}},
	{"getAudit", []string{"getRuntimeAudit"}},
	{"getAwaySummary", []string{"getSessionsByIdAwaySummary"}},
	{"getBenchmarks", []string{"getRuntimeBenchmarks"}},
	{"getCoreSandboxSettings", []string{"getSandboxSettings"}},
	{"getDiagnostics", []string{"getHealthDiagnostics"}},
	{"getExecutionProcess", []string{"getExecutionProcessesById"}},
	{"getExecutionProcessLogs", []string{"getExecutionProcessesByIdLogs"}},
	{"getFinetuning", []string{"getRuntimeFinetuning"}},
	{"getHarnessRadar", []string{"getRuntimeHarnessRadar"}},
	{"getHealth", []string{"getHealth"}},
	{"getLearning", []string{"getRuntimeLearning"}},
	{"getLocalModelCatalog", []string{"getLocalModelsCatalog"}},
	{"getLocalModelHardware", []string{"getLocalModelsHardware"}},
	{"getLspStatus", []string{"getLsp"}},
	{"getMetrics", []string{"getRuntimeMetrics"}},
	{"getOrchestrationSettings", []string{"getSettingsOrchestration"}},
	{"getProposals", []string{"getRuntimeProposals"}},
	{"getProviderKeyStatus", []string{"getProviderKeysByProvider"}},
	{"getRemoteChannels", []string{"getRemoteChannels"}},
	{"getRollouts", []string{"getRuntimeRollouts"}},
	{"getRuntimeMiddleware", []string{"getRuntimeMiddleware"}},
	{"getRuntimeObservations", []string{"getRuntimeObservations"}},
	{"getRuntimeSpans", []string{"getRuntimeSpans"}},
	{"getScheduleRuns", []string{"getSchedulesByIdRuns"}},
	{"getSessionSpecCompletion", []string{"getSessionsByIdSpecCompletion"}},
	{"getSettingsConfigStatus", []string{"getSettingsConfigStatus"}},
	{"getSettingsToolsets", []string{"getSettingsToolsets"}},
	{"getSpec", []string{"getSpecsById"}},
	{"getSpecTrace", []string{"getSpecsByIdTrace"}},
	{"getTaskGraph", []string{"getSessionsByIdRuntimeTaskgraph"}},
	{"getTasks", []string{"getTasks"}},
	{"getTaste", []string{"getRuntimeTaste"}},
	{"getTelegramStatus", []string{"getRemoteTelegramStatus"}},
	{"getTelegramTest", []string{"getRemoteTelegramTest"}},
	{"getTelegramUsers", []string{"getRemoteTelegramUsers"}},
	{"getToolInvocation", []string{"getToolInvocationsById"}},
	{"getToolInvocationEvents", []string{"getToolInvocationsByIdEvents"}},
	{"getTranscript", []string{"getSessionsByIdTranscript"}},
	{"getUntrustedContent", []string{"getSessionsByIdUntrustedContent"}},
	{"getWorkspaceTrust", []string{"getWorkspaceTrust"}},
	{"implementSpec", []string{"postSpecsByIdImplement"}},
	{"importPermissionRules", []string{"postPermissionRulesImport"}},
	{"installPlugin", []string{"postPluginsInstall"}},
	{"installRecipe", []string{"postRecipesInstall"}},
	{"installRecipeFile", []string{"postRecipesInstallFile"}},
	{"installRecipeUrl", []string{"postRecipesInstallUrl"}},
	{"installSkill", []string{"postSkillsInstall"}},
	{"interruptRun", []string{"postSessionsByIdInterrupt"}},
	{"judgeCompare", []string{"postRuntimeCompareJudge"}},
	{"killExecutionProcess", []string{"postExecutionProcessesByIdKill"}},
	{"listCommands", []string{"getCommands"}},
	{"listExecutionBackends", []string{"getExecutionBackends"}},
	{"listExecutionProcesses", []string{"getExecutionProcesses"}},
	{"listExecutionWorkspaces", []string{"getExecutionWorkspaces"}},
	{"listMcpServers", []string{"getMcp"}},
	{"listMemory", []string{"getMemory"}},
	{"listMessages", []string{"getMessages"}},
	{"listNotifications", []string{"getNotifications"}},
	{"listPermissionDenials", []string{"getPermissionDenials"}},
	{"listPermissionRules", []string{"getSessionsByIdPermissionRules"}},
	{"listPersistentPermissionRules", []string{"getPermissionRules"}},
	{"listPlugins", []string{"getPlugins"}},
	{"listRecipeRuns", []string{"getRecipesByIdRuns"}},
	{"listRecipes", []string{"getRecipes"}},
	{"listScheduleAdminAudit", []string{"getSchedulesAudit"}},
	{"listSchedules", []string{"getSchedules"}},
	{"listSessions", []string{"getSessions"}},
	{"listSkillGovernance", []string{"getSkillsProposals"}},
	{"listSkillOptimizationRuns", []string{"getRuntimeSkilloptRuns"}},
	{"listSkills", []string{"getSkills"}},
	{"listSpecs", []string{"getSpecs"}},
	{"listTeams", []string{"getTeams"}},
	{"listTerminalBenchTasks", []string{"getRuntimeTerminalBenchTasks"}},
	{"listToolInvocations", []string{"getSessionsByIdToolInvocations"}},
	{"listToolsetGateways", []string{"getToolsetsGateways"}},
	{"listToolsets", []string{"getToolsets"}},
	{"orchestrate", []string{"postSessionsByIdOrchestrate"}},
	{"parseRecipeDeeplink", []string{"postRecipesDeeplinkParse"}},
	{"patchSchedule", []string{"patchSchedulesById"}},
	{"pauseGoal", []string{"postSessionsByIdGoalPause"}},
	{"pauseSchedule", []string{"postSchedulesByIdPause"}},
	{"planSpec", []string{"postSpecsByIdPlan"}},
	{"probeLocalModelEndpoint", []string{"postLocalModelsProbe"}},
	{"probeMcpServer", []string{"postMcpServersByNameProbe"}},
	{"promoteHarnessRadarProposal", []string{"postRuntimeHarnessRadarProposalsByIdPromote"}},
	{"proposeSkillOptimizationCandidate", []string{"postRuntimeSkilloptRunsByIdProposeCandidate"}},
	{"quarantineSkillProposal", []string{"postSkillsProposalsByIdQuarantine"}},
	{"readSkill", []string{"getSkillsBySlug"}},
	{"reloadPlugins", []string{"postPluginsReload"}},
	{"reloadSettingsConfig", []string{"postSettingsReload"}},
	{"renderRecipe", []string{"postRecipesRender"}},
	{"resolvePlan", []string{"postSessionsByIdResolvePlan"}},
	{"resolveToolApproval", []string{"postSessionsByIdToolApproval"}},
	{"resumeGoal", []string{"postSessionsByIdGoalResume"}},
	{"resumeSchedule", []string{"postSchedulesByIdResume"}},
	{"resumeSession", []string{"postSessionsByIdResume"}},
	{"rewindSession", []string{"postSessionsByIdRewind"}},
	{"runBenchmark", []string{"postRuntimeBenchmark"}},
	{"runCompare", []string{"postRuntimeCompare"}},
	{"runRecipe", []string{"postRecipesByIdRun"}},
	{"runScheduleNow", []string{"postSchedulesByIdRun"}},
	{"runSkillProposalBenchmark", []string{"postSkillsProposalsByIdRunBenchmark"}},
	{"runTerminalBenchTask", []string{"postRuntimeTerminalBenchRun"}},
	{"saveCoreSandboxSettings", []string{"putSandboxSettings"}},
	{"saveExecutionNetworkProfile", []string{"putExecutionNetworkProfilesById"}},
	{"saveLspConfig", []string{"putLsp"}},
	{"saveMcpServer", []string{"postMcpServers"}},
	{"saveOrchestrationSettings", []string{"putSettingsOrchestration"}},
	{"saveProviderKey", []string{"putProviderKeysByProvider"}},
	{"saveScheduleTimeZone", []string{"putSchedulesByIdTimeZone"}},
	{"saveSettingsToolset", []string{"putSettingsToolsetsById"}},
	{"saveSkill", []string{"putSkillsBySlug"}},
	{"scheduleHarnessRadarRefresh", []string{"postRuntimeHarnessRadarSchedule"}},
	{"scheduleRecipe", []string{"postRecipesByIdSchedule"}},
	{"searchSessions", []string{"getSessionsSearch"}},
	{"setDefaultExecutionBackend", []string{"patchExecutionBackendsDefault"}},
	{"setGoal", []string{"postSessionsByIdGoal"}},
	{"setPermissionMode", []string{"postSessionsByIdPermissionMode"}},
	{"setPluginEnabled", []string{"postPluginsByIdDisable", "postPluginsByIdEnable"}},
	{"setRuntimeMiddlewareEnabled", []string{"putRuntimeMiddlewareByIdEnabled"}},
	{"setWorkspaceTrust", []string{"patchWorkspaceTrust"}},
	{"smokeLocalModelChat", []string{"postLocalModelsChatSmoke"}},
	{"steerMessage", []string{"postSessionsByIdSteer"}},
	{"suggestLocalModelProvider", []string{"postLocalModelsAddProvider"}},
	{"transitionSkillLifecycle", []string{"postSkillsBySlugActivate", "postSkillsBySlugQuarantine", "postSkillsBySlugRetire"}},
	{"updateExecutionBackend", []string{"patchExecutionBackendsById"}},
	{"validateRecipe", []string{"postRecipesValidate"}},
	{"writeExecutionProcessStdin", []string{"postExecutionProcessesByIdStdin"}},
}

// daemonBarrels are read together with every module their export lines reach.
var daemonBarrels = map[string]bool{
	daemonCore + "lib/daemon.ts": true,
	daemonCore + "lib/types.ts":  true,
}

// daemonRawCalls counts, per file, the hand-written requests that are allowed outside the generated client.
var daemonRawCalls = map[string]int{
	daemonStream:                                                   2,
	daemonCore + "lib/daemon/transport.ts":                         1,
	daemonCore + "lib/daemon/browserWorkspace.ts":                  1,
	daemonCore + "lib/daemon/cli-providers.ts":                     1,
	daemonCore + "lib/daemon/delivery-environments-attention.ts":   1,
	daemonCore + "lib/daemon/drivers.ts":                           1,
	daemonCore + "lib/daemon/sessions-permissions.ts":              2,
	daemonCore + "lib/daemon/workspace-files.ts":                   2,
	"packages/agent-ui-web/src/App.tsx":                            1,
	"packages/agent-ui-web/src/components/InputBar.tsx":            4,
	daemonCore + "lib/accounts/accounts.ts":                        1,
	daemonComponents + "components/review/runChangesClient.ts":     1,
	daemonHooks + "hooks/useWorkspaceStartupProjection.ts":         1,
	"packages/agent-ui-web/src/contexts/DaemonContext.tsx":         1,
	"packages/agent-ui-web/src/contexts/SessionContext.tsx":        6,
	daemonWorkbench + "components/runtime/ContextRuntimePanel.tsx": 4,
	daemonWorkbench + "components/runtime/contextStatus.ts":        1,
}

var (
	daemonRawCall    = regexp.MustCompile(`\bfetch\s*\(|\bnew\s+EventSource\b|\bnew\s+XMLHttpRequest\b`)
	daemonFetchCall  = regexp.MustCompile(`\bdaemonFetch\s*\(`)
	daemonExportFrom = regexp.MustCompile(`(?m)^export\s+(?:type\s+)?\*\s+from\s+["'](\.[^"']+)\.js["']`)
	daemonTokenQuery = regexp.MustCompile(`\bsearchParams\.(?:set|append)\s*\(\s*['"]access_token['"]`)
	daemonHandBuilt  = regexp.MustCompile(`\bfetch\s*\(|\bdaemonFetch\s*\(|\bnew\s+URL\s*\(`)
	daemonBodyEnd    = regexp.MustCompile(`(?m)^\}$`)
)

func daemonReport(t *testing.T, v Violation) {
	t.Helper()
	t.Errorf("%s:%d: %s: %s", v.File, v.Line, v.Rule, v.Detail)
}

func daemonRead(t *testing.T, file string) string {
	t.Helper()
	raw, err := os.ReadFile(filepath.Join(daemonClientRoot, filepath.FromSlash(file)))
	if err != nil {
		t.Fatalf("%s:0: read: %v", file, err)
	}
	return strings.ReplaceAll(string(raw), "\r\n", "\n")
}

func daemonBarrel(t *testing.T, file string, seen map[string]bool) []string {
	t.Helper()
	if seen[file] {
		return nil
	}
	seen[file] = true
	source := daemonRead(t, file)
	parts := []string{source}
	for _, at := range daemonExportFrom.FindAllStringSubmatchIndex(source, -1) {
		target := path.Join(path.Dir(file), source[at[2]:at[3]]) + ".ts"
		if _, err := os.Stat(filepath.Join(daemonClientRoot, filepath.FromSlash(target))); err != nil {
			t.Fatalf("%s:%d: daemon-generated: exported module %s cannot be read: %v", file, daemonLine(source, at[0]), target, err)
		}
		parts = append(parts, daemonBarrel(t, target, seen)...)
	}
	return parts
}

func daemonJoined(t *testing.T, patterns []string) string {
	t.Helper()
	var parts []string
	for _, pattern := range patterns {
		if daemonBarrels[pattern] {
			modules := daemonBarrel(t, pattern, map[string]bool{})
			if len(modules) < 2 {
				t.Fatalf("%s:0: daemon-generated: the barrel exports no module", pattern)
			}
			parts = append(parts, modules...)
			continue
		}
		if !strings.Contains(pattern, "*") {
			parts = append(parts, daemonRead(t, pattern))
			continue
		}
		matches, err := filepath.Glob(filepath.Join(daemonClientRoot, filepath.FromSlash(pattern)))
		if err != nil || len(matches) == 0 {
			t.Fatalf("%s:0: read: no file matches (%v)", pattern, err)
		}
		for _, match := range matches {
			relative, err := filepath.Rel(daemonClientRoot, match)
			if err != nil {
				t.Fatalf("%s:0: read: %v", match, err)
			}
			parts = append(parts, daemonRead(t, filepath.ToSlash(relative)))
		}
	}
	return strings.Join(parts, "\n")
}

func daemonLine(source string, offset int) int {
	return strings.Count(source[:offset], "\n") + 1
}

func daemonBlock(source string, opening *regexp.Regexp) (string, bool) {
	start := opening.FindStringIndex(source)
	if start == nil {
		return "", false
	}
	end := daemonBodyEnd.FindStringIndex(source[start[1]:])
	if end == nil {
		return "", false
	}
	return source[start[0] : start[1]+end[1]], true
}

// TestDaemonHelpersUseTheGeneratedClient holds every listed daemon call to the generated OpenAPI client.
func TestDaemonHelpersUseTheGeneratedClient(t *testing.T) {
	source := daemonJoined(t, daemonModules)
	generated := daemonRead(t, daemonGenerated)
	const rule = "daemon-generated"
	for _, helper := range daemonHelpers {
		report := func(detail string) {
			t.Helper()
			daemonReport(t, Violation{File: daemonCore + "lib/daemon", Rule: rule, Detail: detail})
		}
		for _, operation := range helper.operations {
			if !regexp.MustCompile(`"operationId":\s*"` + operation + `"`).MatchString(generated) {
				daemonReport(t, Violation{File: daemonGenerated, Rule: rule, Detail: "Generated daemon OpenAPI client is missing " + operation + "."})
			}
		}
		body, ok := daemonBlock(source, regexp.MustCompile(`(?m)^export\s+async\s+function\s+`+helper.name+`\s*[(<]`))
		if !ok {
			report("Missing exported daemon helper " + helper.name + ".")
			continue
		}
		for _, operation := range helper.operations {
			if !regexp.MustCompile(`\brequestDaemonApi\s*[<(][\s\S]*"` + operation + `"`).MatchString(body) {
				report(helper.name + " must use requestDaemonApi with " + operation + ".")
			}
		}
		if daemonHandBuilt.MatchString(body) {
			report(helper.name + " must not hand-construct direct fetch calls.")
		}
	}
}

// TestNoHandWrittenDaemonRequestOutsideTheGeneratedClient allows only the counted raw requests.
func TestNoHandWrittenDaemonRequestOutsideTheGeneratedClient(t *testing.T) {
	const rule = "daemon-generated-final-policy"
	packages, err := filepath.Glob(filepath.Join(daemonClientRoot, "packages", "agent-ui-*"))
	if err != nil || len(packages) == 0 {
		t.Fatalf("packages/agent-ui-*:0: %s: no package found (%v)", rule, err)
	}
	found := map[string][]int{}
	for _, dir := range packages {
		err := filepath.WalkDir(filepath.Join(dir, "src"), func(path string, entry fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			name := entry.Name()
			if entry.IsDir() || !(strings.HasSuffix(name, ".ts") || strings.HasSuffix(name, ".tsx")) || strings.Contains(name, ".test.") {
				return nil
			}
			relative, err := filepath.Rel(daemonClientRoot, path)
			if err != nil {
				return err
			}
			file := filepath.ToSlash(relative)
			source := daemonRead(t, file)
			for _, at := range daemonTokenQuery.FindAllStringIndex(source, -1) {
				daemonReport(t, Violation{File: file, Line: daemonLine(source, at[0]), Rule: rule, Detail: "openEventStream must not put the token in the URL query string."})
			}
			if file == daemonGenerated {
				return nil
			}
			for _, at := range daemonRawCall.FindAllStringIndex(source, -1) {
				found[file] = append(found[file], daemonLine(source, at[0]))
			}
			for _, at := range daemonFetchCall.FindAllStringIndex(source, -1) {
				if !strings.HasSuffix(source[:at[0]], "function ") {
					found[file] = append(found[file], daemonLine(source, at[0]))
				}
			}
			return nil
		})
		if err != nil {
			t.Fatalf("%s:0: %s: %v", dir, rule, err)
		}
	}
	for file, lines := range found {
		if len(lines) > daemonRawCalls[file] {
			for _, line := range lines {
				daemonReport(t, Violation{File: file, Line: line, Rule: rule, Detail: "no direct fetch outside openEventStream and the listed calls (" + strconv.Itoa(daemonRawCalls[file]) + " allowed here); add the route to the manifest/OpenAPI contract and call requestDaemonApi."})
			}
		}
	}
	for file, allowed := range daemonRawCalls {
		if len(found[file]) < allowed {
			daemonReport(t, Violation{File: file, Rule: rule, Detail: "a listed raw request is no longer made; lower its count"})
		}
	}
}

// TestEventStreamSendsTheTokenInAHeader keeps the one streaming request authorised by header.
func TestEventStreamSendsTheTokenInAHeader(t *testing.T) {
	const rule = "daemon-generated-final-policy"
	body, ok := daemonBlock(daemonRead(t, daemonStream), regexp.MustCompile(`(?m)^export\s+function\s+openEventStream\s*\(`))
	if !ok {
		daemonReport(t, Violation{File: daemonStream, Rule: rule, Detail: "Missing openEventStream SSE helper."})
		return
	}
	if !daemonRawCall.MatchString(body) {
		daemonReport(t, Violation{File: daemonStream, Rule: rule, Detail: "openEventStream no longer holds the allowed raw request."})
	}
	if !regexp.MustCompile(`\bheaders:\s*tokenHeaders`).MatchString(body) {
		daemonReport(t, Violation{File: daemonStream, Rule: rule, Detail: "openEventStream must send token via Authorization: Bearer header, not URL query param."})
	}
}

func daemonRequire(t *testing.T, wirings []daemonWiring) {
	t.Helper()
	for _, wiring := range wirings {
		source := daemonJoined(t, wiring.files)
		for _, pattern := range wiring.patterns {
			if !regexp.MustCompile(pattern).MatchString(source) {
				daemonReport(t, Violation{File: strings.Join(wiring.files, ", "), Rule: wiring.rule, Detail: "missing " + pattern})
			}
		}
	}
}

// TestSharedSurfacesStayWired holds each settings and session surface from its state to its view.
func TestSharedSurfacesStayWired(t *testing.T) {
	const (
		execution  = "execution-settings-surface"
		sandbox    = "sandbox-settings-surface"
		backend    = "session-execution-backend"
		export     = "session-markdown-export"
		thinking   = "session-thinking-controls"
		reload     = "settings-hot-reload"
		middleware = "settings-runtime-middleware"
		proposals  = "settings-skill-proposals"
		toolsets   = "settings-toolsets-editor"
		gateways   = "toolset-gateways-status"
	)
	files := func(names ...string) []string { return names }
	paneProps := files(daemonComponents + "components/settings/SettingsPaneProps.ts")
	tabTypes := files(daemonComponents + "components/settings/types.ts")
	cards := daemonSettings + "components/settings/tabs/execution/"
	skills := daemonComponents + "components/settings/tabs/skills/"
	store := files(daemonCore + "state/executionStore.ts")
	lifecycle := files(daemonComponents + "hooks/useSessionLifecycle.ts")
	adminActions := files(daemonComponents + "hooks/app/useAppAdminActions.ts")
	props := daemonComponents + "lib/appSurfaceProps/"
	daemonRequire(t, []daemonWiring{
		{execution, tabTypes, []string{
			`export type SettingsTab =(?:\s*\|\s*"[^"]*")*?\s*\|\s+"execution"`,
		}},
		{execution, paneProps, []string{
			`executionBackendRegistry`,
			`executionDoctorReports`,
			`coreSandboxSettings`,
			`onSetDefaultExecutionBackend`,
			`onSetExecutionBackendEnabled`,
			`onSaveExecutionBackendResourceLimits`,
			`onSaveExecutionBackendNetworkProfile`,
			`onSaveCoreSandboxTier`,
			`onSaveExecutionNetworkProfileDefinition`,
			`onDeleteExecutionNetworkProfileDefinition`,
		}},
		{execution, files(cards + "ExecutionBackendLimitsForm.tsx"), []string{
			`Capabilities`,
			`ResourceLimitInput`,
			`Apply caps`,
		}},
		{execution, files(cards + "ExecutionBackendCard.tsx"), []string{
			`Run doctor`,
			`Set default`,
			`Disable`,
			`Enable`,
			`Network:`,
		}},
		{execution, files(cards + "ExecutionNetworkProfilesPanel.tsx"), []string{
			`Workspace network profile`,
			`Save profile`,
			`Delete profile`,
			`Profile ID`,
		}},
		{execution, store, []string{
			`listExecutionBackends`,
			`getCoreSandboxSettings`,
			`saveCoreSandboxSettings`,
			`doctorExecutionBackend`,
			`setDefaultExecutionBackend`,
			`updateExecutionBackend`,
			`saveExecutionNetworkProfile`,
			`deleteExecutionNetworkProfile`,
			`loadBackends:`,
			`doctorBackend:`,
			`setDefaultBackend:`,
			`setBackendEnabled:`,
			`saveResourceLimits:`,
			`saveCoreSandboxTier:`,
			`saveNetworkProfile:`,
			`saveNetworkProfileDefinition:`,
			`deleteNetworkProfileDefinition:`,
		}},
		{execution, files(daemonComponents + "hooks/app/useAppEffects.ts"), []string{
			`settingsTab === "execution"[\s\S]{0,160}loadExecutionBackends\(\)[\s\S]{0,160}void loadDiagnostics\(\)`,
		}},
		{sandbox, daemonModules, []string{
			`function getCoreSandboxSettings\([^;{]*\): Promise<CoreSandboxSettings>`,
			`function saveCoreSandboxSettings\([^;]*?\): Promise<CoreSandboxSettings>`,
		}},
		{sandbox, daemonTypes, []string{
			`CoreSandboxSettings`,
			`CoreSandboxTier`,
		}},
		{sandbox, files(daemonCoding+"shell.rs", daemonCoding+"shell/*.rs"), []string{
			`sandbox_disabled_for_workspace`,
		}},
		{sandbox, files(daemonCoding+"repl_tool.rs", daemonCoding+"repl_tool/*.rs"), []string{
			`sandbox_required = true`,
		}},
		{sandbox, files(daemonCoding+"background_shell.rs", daemonCoding+"background_shell/*.rs"), []string{
			`apply_local_sandbox`,
		}},
		{backend, lifecycle, []string{
			`executionBackend:\s*""`,
			`executionWorkspaceId:\s*""`,
			`executionBackend:\s*(?:newSessionControls|controls)\.executionBackend\.trim\(\) \|\| undefined`,
			`executionWorkspaceId:\s*(?:newSessionControls|controls)\.executionWorkspaceId\.trim\(\) \|\| undefined`,
		}},
		{backend, daemonModules, []string{
			`executionBackend\?: string`,
			`executionWorkspaceId\?: string`,
			`executionBackend:\s*controls\?\.executionBackend`,
			`executionWorkspaceId:\s*controls\?\.executionWorkspaceId`,
		}},
		{backend, daemonTypes, []string{
			`executionBackend\?: string \| null`,
			`executionWorkspaceId\?: string \| null`,
		}},
		{backend, store, []string{
			`listExecutionBackends\(config, workspaceRoot \|\| undefined\)`,
			`listExecutionWorkspaces\(config, workspaceRoot\)`,
			`createExecutionWorkspace\(`,
		}},
		{backend, files(props + "buildSidebarProps.ts"), []string{
			`executionBackendRegistry:\s*params\.execution\.backendRegistry`,
			`executionWorkspaces:\s*params\.execution\.workspaces`,
		}},
		{export, files(daemonHooks + "hooks/app/useAppSessionActions.ts"), []string{
			`getTranscript,`,
			`sessionExportPending`,
			`async function exportSessionMarkdown\(\)`,
			`renderTranscriptMarkdown\(selected,`,
			`downloadTextFile\(`,
		}},
		{export, files(daemonHooks + "components/app/sessionExport.ts"), []string{
			`\$\{hostAppName\(\)\} session export`,
			`markdownMessageSection\(\s*"User"`,
			`markdownMessageSection\(\s*hostOption\("assistantExportLabel"\)`,
			`markdownMessageSection\(\s*"Compaction"`,
		}},
		{export, files(props + "buildWorkbenchProps.ts"), []string{
			`onExportSessionMarkdown:\s*params\.exportSessionMarkdown`,
		}},
		{thinking, lifecycle, []string{
			`thinkingBudgetTokens:\s*parseThinkingBudget`,
			`disableThinking:\s*(?:newSessionControls|controls)\.disableThinking`,
			`function parseThinkingBudget`,
		}},
		{thinking, daemonModules, []string{
			`thinkingBudgetTokens\?: number`,
			`disableThinking\?: boolean`,
			`thinkingBudgetTokens:\s*controls\?\.thinkingBudgetTokens`,
			`disableThinking:\s*controls\?\.disableThinking`,
		}},
		{thinking, daemonTypes, []string{
			`thinkingBudgetTokens\?: number \| null`,
			`disableThinking\?: boolean`,
		}},
		{reload, daemonTypes, []string{
			`export interface SettingsConfigStatus`,
			`export interface SettingsConfigFile`,
			`export interface SettingsReloadResponse`,
		}},
		{reload, daemonModules, []string{
			`function getSettingsConfigStatus\([^;{]*\): Promise<SettingsConfigStatus>`,
			`function reloadSettingsConfig\([^;{]*\): Promise<SettingsReloadResponse>`,
		}},
		{reload, files(daemonGenerated), []string{
			`"path":\s*"/settings/config-status"`,
			`"path":\s*"/settings/reload"`,
		}},
		{reload, files(daemonComponents + "hooks/useOrchestrationSettings.ts"), []string{
			`settingsConfigStatus`,
			`settingsConfigFingerprintRef`,
			`setVisibleInterval|window\.setInterval`,
			`reloadSettingsConfig`,
		}},
		{reload, paneProps, []string{
			`settingsConfigStatus`,
		}},
		{reload, files(props + "buildSettingsPaneProps.ts"), []string{
			`settingsConfigStatus:\s*orchestration\.settingsConfigStatus`,
			`onReloadSettingsConfig:\s*\(\) => void orchestration\.reloadSettingsConfigNow\(\)`,
		}},
		{middleware, tabTypes, []string{
			`\|\s*"runtime"`,
		}},
		{middleware, adminActions, []string{
			`toggleRuntimeMiddleware`,
			`setRuntimeMiddlewareEnabled`,
		}},
		{middleware, files(daemonComponents + "hooks/app/surfaces/settingsSurface.ts"), []string{
			`runtimeMiddlewareSnapshot: runtime\.runtimeMiddlewareSnapshot`,
			`toggleRuntimeMiddleware: \(id: string, enabled: boolean\) => toggleRuntimeMiddleware\(id, enabled\)`,
		}},
		{middleware, files(props + "buildSettingsPaneProps.ts"), []string{
			`middlewareSnapshot: runtimeMiddlewareSnapshot`,
			`onToggleRuntimeMiddleware: \(id(?:: string)?, enabled(?:: boolean)?\) =>\s*void toggleRuntimeMiddleware\(id, enabled\)`,
		}},
		{proposals, daemonTypes, []string{
			`interface SkillGovernanceResponse`,
			`interface SkillProposalRecord`,
			`interface SkillOptMetaSkill`,
			`metaSkill: SkillOptMetaSkill`,
			`interface SkillOptimizationCandidateProposal`,
		}},
		{proposals, daemonModules, []string{
			`listSkillGovernance`,
			`quarantineSkillProposal`,
			`runSkillProposalBenchmark`,
			`reviewSkillProvenance`,
			`transitionSkillLifecycle`,
			`listSkillOptimizationRuns`,
			`createSkillOptimizationRun`,
			`executeSkillOptimizationEpoch`,
			`proposeSkillOptimizationCandidate`,
		}},
		{proposals, files(daemonGenerated), []string{
			`/skills/training-runs/\{id\}/propose-candidate`,
			`postRuntimeSkilloptRunsByIdProposeCandidate`,
		}},
		{proposals, files(daemonComponents + "hooks/useSkillsRuntime.ts"), []string{
			`skillGovernance`,
			`selectedSkillProposalId`,
			`quarantineSelectedSkillProposal`,
			`runSelectedSkillProposalBenchmark`,
			`reviewSkillDraftProvenance`,
			`skillDraftProvenanceReview`,
			`skillOptimizationRuns`,
			`createSkillTrainingRun`,
			`executeSelectedSkillOptimizationEpoch`,
			`proposeCandidateForSelectedSkillOptimizationRun`,
		}},
		{proposals, files(daemonComponents+"components/settings/tabs/SkillsTab.tsx", skills+"SkillsTabViews.tsx"), []string{
			`function SkillsProposalsView`,
			`Proposals`,
			`Training`,
			`onQuarantineProposal`,
			`onRunBenchmark`,
		}},
		{proposals, files(skills + "SkillGovernancePanel.tsx"), []string{
			`Latest verdict`,
		}},
		{proposals, files(skills + "SkillTrainingPanel.tsx"), []string{
			`export function SkillTrainingPanel`,
		}},
		{proposals, files(skills+"SkillTrainingPanel.tsx", skills+"SkillTrainingRunDetail.tsx"), []string{
			`Run epoch`,
			`Generate candidate`,
			`Meta-skill guidance`,
			`pendingCandidateProposals`,
		}},
		{proposals, files(daemonSettings + "components/settings/tabs/skills/SkillShared.tsx"), []string{
			`SkillBodyPreview`,
		}},
		{proposals, files(skills + "SkillOptimizationPanel.tsx"), []string{
			`onReviewDraftProvenance`,
			`SkillProvenanceReviewPanel`,
		}},
		{proposals, files(skills + "SkillProvenanceReviewPanel.tsx"), []string{
			`recommendedLifecycle`,
			`normalizedSourceUrl`,
		}},
		{toolsets, daemonTypes, []string{
			`export interface SettingsToolsetsResponse`,
		}},
		{toolsets, daemonModules, []string{
			`export async function getSettingsToolsets`,
			`export async function saveSettingsToolset`,
			`export async function deleteSettingsToolset`,
		}},
		{toolsets, tabTypes, []string{
			`export type SettingsTab =(?:\s*\|\s*"[^"]*")*?\s*\|\s+"tools"`,
		}},
		{toolsets, paneProps, []string{
			`onSaveToolset`,
			`onDeleteToolset`,
		}},
		{toolsets, adminActions, []string{
			`loadSettingsToolsets`,
			`submitSettingsToolset`,
			`removeSettingsToolset`,
		}},
		{toolsets, files(props + "buildSettingsPaneProps.ts"), []string{
			`onRefreshToolsets:\s*\(\) => void loadSettingsToolsets\(\)`,
			`onSaveToolset:\s*\(\) => void submitSettingsToolset\(\)`,
			`onDeleteToolset:\s*\(id(?:: string)?\) => void removeSettingsToolset\(id\)`,
		}},
		{gateways, daemonTypes, []string{
			`export interface ToolGatewayStatus`,
			`export interface ToolGatewaySnapshot`,
		}},
		{gateways, daemonModules, []string{
			`export async function listToolsetGateways`,
			`function listToolsetGateways\([^;{]*\): Promise<ToolGatewaySnapshot>`,
		}},
		{gateways, files(props + "buildSettingsPaneProps.ts"), []string{
			`gatewaySnapshot:\s*toolGatewaySnapshot`,
		}},
	})
}

// TestScheduleRunContextReachesTheView holds the schedule fields from the protocol types to the runtime view.
func TestScheduleRunContextReachesTheView(t *testing.T) {
	const rule = "daemon-generated-schedules"
	const utils = daemonWorkbench + "components/runtime/runtimeUtils.ts"
	const hook = daemonCore + "hooks/runtime/useSchedulesRuntime.ts"
	types := daemonJoined(t, daemonTypes)
	view := daemonRead(t, utils)
	body := func(name string) string {
		block, ok := daemonBlock(types, regexp.MustCompile(`(?m)^export interface `+name+`\b`))
		if !ok {
			daemonReport(t, Violation{File: daemonCore + "lib/types", Rule: rule, Detail: "Missing exported interface " + name + "."})
		}
		return block
	}
	event := body("ScheduleRunEvent")
	for _, field := range []string{"mode", "toolset", "executionBackend", "workdir", "skills", "deliveryKinds", "sourceRecipeId"} {
		if !regexp.MustCompile(field + `\??:`).MatchString(event) {
			daemonReport(t, Violation{File: daemonCore + "lib/types", Rule: rule, Detail: "ScheduleRunEvent must expose persisted run context field " + field + "."})
		}
		if !regexp.MustCompile(`run\.` + field).MatchString(view) {
			daemonReport(t, Violation{File: utils, Rule: rule, Detail: "Runtime schedules panel must render schedule run context field " + field + "."})
		}
	}
	if !regexp.MustCompile(`details\??:`).MatchString(body("ScheduleAdminAuditEvent")) {
		daemonReport(t, Violation{File: daemonCore + "lib/types", Rule: rule, Detail: "ScheduleAdminAuditEvent must expose redacted audit details."})
	}
	daemonRequire(t, []daemonWiring{
		{rule, []string{utils}, []string{`formatScheduleRunContext`, `formatScheduleAdminAuditDetails`}},
		{rule, []string{hook}, []string{`createSchedule`, `listScheduleAdminAudit`, `scheduleAdminAudit`, `patchSchedule`, `ScheduleDraft`}},
	})
}
