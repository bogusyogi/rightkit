package dogfood

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"sort"
	"strings"
	"time"
)

type DriftError struct{ Message string }

func (e DriftError) Error() string { return e.Message }

func drift(format string, args ...any) error {
	return DriftError{fmt.Sprintf(format, args...)}
}

func digestOf(items []string) string {
	sorted := append([]string(nil), items...)
	sort.Strings(sorted)
	sum := sha256.Sum256([]byte(strings.Join(sorted, "\n")))
	return "xxh:" + hex.EncodeToString(sum[:])[:32]
}

func canonicalJSON(value any) string {
	encoded, _ := json.Marshal(sortKeys(value))
	return string(encoded)
}

func sortKeys(value any) any {
	switch typed := value.(type) {
	case map[string]any:
		keys := make([]string, 0, len(typed))
		for key := range typed {
			keys = append(keys, key)
		}
		sort.Strings(keys)
		ordered := orderedMap{keys: keys, values: map[string]any{}}
		for _, key := range keys {
			ordered.values[key] = sortKeys(typed[key])
		}
		return ordered
	case []any:
		out := make([]any, len(typed))
		for i, item := range typed {
			out[i] = sortKeys(item)
		}
		return out
	default:
		return value
	}
}

type orderedMap struct {
	keys   []string
	values map[string]any
}

func (o orderedMap) MarshalJSON() ([]byte, error) {
	var out strings.Builder
	out.WriteString("{")
	for i, key := range o.keys {
		if i > 0 {
			out.WriteString(",")
		}
		name, _ := json.Marshal(key)
		value, err := json.Marshal(o.values[key])
		if err != nil {
			return nil, err
		}
		out.Write(name)
		out.WriteString(":")
		out.Write(value)
	}
	out.WriteString("}")
	return []byte(out.String()), nil
}

func schemaFingerprint(schema any) any {
	object, ok := schema.(map[string]any)
	if !ok || len(object) == 0 {
		return nil
	}
	sum := sha256.Sum256([]byte(canonicalJSON(object)))
	return "sha256:" + hex.EncodeToString(sum[:])
}

func asMap(value any) map[string]any {
	if object, ok := value.(map[string]any); ok {
		return object
	}
	return map[string]any{}
}

var httpMethods = SetOf("get", "post", "put", "patch", "delete", "head", "options")

func OpenAPIOperations(rig *Rig) ([]map[string]any, error) {
	response := rig.HTTP("GET", product.ContractPath, nil)
	if !response.OK {
		response = rig.HTTP("GET", product.ContractFallbackPath, nil)
	}
	if !response.OK {
		return nil, drift("OpenAPI contract unavailable: status=%d", response.Status)
	}
	var doc map[string]any
	if err := json.Unmarshal(response.Body, &doc); err != nil {
		return nil, err
	}
	var ops []map[string]any
	if paths, ok := doc["paths"].(map[string]any); ok {
		pathNames := make([]string, 0, len(paths))
		for path := range paths {
			pathNames = append(pathNames, path)
		}
		sort.Strings(pathNames)
		for _, path := range pathNames {
			methods := asMap(paths[path])
			methodNames := make([]string, 0, len(methods))
			for method := range methods {
				methodNames = append(methodNames, method)
			}
			sort.Strings(methodNames)
			for _, method := range methodNames {
				if !httpMethods[strings.ToLower(method)] {
					continue
				}
				operation := asMap(methods[method])
				body := asMap(operation["requestBody"])
				content := asMap(body["content"])
				requestSchema := asMap(content["application/json"])["schema"]
				responses := asMap(operation["responses"])
				successCode, successValue := "200", map[string]any{}
				codes := make([]string, 0, len(responses))
				for code := range responses {
					codes = append(codes, code)
				}
				sort.Strings(codes)
				for _, code := range codes {
					if strings.HasPrefix(code, "2") {
						successCode, successValue = code, asMap(responses[code])
						break
					}
				}
				responseSchema := asMap(asMap(successValue["content"])["application/json"])["schema"]
				errorsList := []string{}
				for _, code := range codes {
					if strings.HasPrefix(code, "4") || strings.HasPrefix(code, "5") {
						errorsList = append(errorsList, code)
					}
				}
				auth := "daemonBearer"
				if security, present := operation["security"].([]any); present && len(security) == 0 {
					auth = "none"
				}
				required, _ := body["required"].(bool)
				ops = append(ops, map[string]any{
					"method": strings.ToUpper(method), "path": path, "operationId": operation["operationId"],
					"auth": auth, "requestSchema": schemaFingerprint(requestSchema), "requestRequired": required,
					"responseSchema": schemaFingerprint(responseSchema), "successStatus": successCode, "errorStatuses": errorsList,
				})
			}
		}
	} else if endpoints, ok := doc["endpoints"].([]any); ok {
		for _, raw := range endpoints {
			endpoint := asMap(raw)
			ops = append(ops, map[string]any{
				"method": strings.ToUpper(stringOf(endpoint["method"])), "path": stringOf(endpoint["path"]),
				"operationId": endpoint["operationId"], "auth": "daemonBearer", "requestSchema": nil,
				"requestRequired": false, "responseSchema": nil, "successStatus": "200", "errorStatuses": []string{},
			})
		}
	}
	if len(ops) == 0 {
		return nil, drift("contract returned zero endpoints")
	}
	return ops, nil
}

type SourceInventory struct {
	Available bool
	Reason    string
	CLI       []string
	Slash     []string
}

func ReadSourceInventory(rig *Rig) SourceInventory {
	out := rig.CLI([]string{product.InventoryCommand, "--json"}, 60*time.Second, "")
	if out.Timeout || out.RC != 0 {
		reason := out.Err
		return SourceInventory{Reason: reason[:min(200, len(reason))]}
	}
	var doc struct {
		CLI   []string `json:"cli"`
		Slash []string `json:"slash"`
	}
	if err := json.Unmarshal([]byte(out.Out), &doc); err != nil {
		return SourceInventory{Reason: "unparseable: " + err.Error()}
	}
	return SourceInventory{Available: true, CLI: doc.CLI, Slash: doc.Slash}
}

type Inventory struct {
	Operations       []string
	Routes           []map[string]any
	OpenAPIDigest    string
	SchemaDigest     string
	CLILeaves        []string
	CLIDigest        string
	SlashEntries     []string
	SlashDigest      string
	SourceAvailable  bool
	SourceUnavailble string
}

func Capture(rig *Rig) (Inventory, error) {
	source := ReadSourceInventory(rig)
	ops, err := OpenAPIOperations(rig)
	if err != nil {
		return Inventory{}, err
	}
	routeKeys := make([]string, 0, len(ops))
	schemaPayload := make([]string, 0, len(ops))
	for _, op := range ops {
		routeKeys = append(routeKeys, fmt.Sprintf("%s %s", op["method"], op["path"]))
		schemaPayload = append(schemaPayload, canonicalJSON(op))
	}
	sortedKeys := append([]string(nil), routeKeys...)
	sort.Strings(sortedKeys)
	inventory := Inventory{
		Operations: sortedKeys, Routes: ops, OpenAPIDigest: digestOf(routeKeys), SchemaDigest: digestOf(schemaPayload),
		CLILeaves: sortedCopy(source.CLI), SlashEntries: sortedCopy(source.Slash), SourceAvailable: source.Available,
	}
	if source.Available {
		inventory.CLIDigest = digestOf(source.CLI)
		inventory.SlashDigest = digestOf(source.Slash)
	} else {
		inventory.SourceUnavailble = source.Reason
	}
	return inventory, nil
}

func sortedCopy(items []string) []string {
	out := append([]string{}, items...)
	sort.Strings(out)
	return out
}

func LoadCanonRegistry(path string) (map[string]any, error) {
	data, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		return nil, drift("canon registry not found: %s", path)
	}
	var doc map[string]any
	if err == nil {
		err = json.Unmarshal(data, &doc)
	}
	if err != nil {
		return nil, drift("canon registry unparseable: %v", err)
	}
	if _, present := doc["cases"]; !present {
		return nil, drift("canon registry missing 'cases' key")
	}
	return doc, nil
}

type RegistrySummary struct {
	CaseCount      int
	AmendmentCount int
	CaseIDs        []string
	AmendmentIDs   []string
}

func idOf(row any) (string, map[string]any, bool) {
	object, ok := row.(map[string]any)
	if !ok {
		return "", nil, false
	}
	id := stringOf(object["id"])
	return id, object, strings.TrimSpace(id) != ""
}

func truthy(value any) bool {
	switch typed := value.(type) {
	case nil:
		return false
	case bool:
		return typed
	case string:
		return typed != ""
	case float64:
		return typed != 0
	default:
		return true
	}
}

func duplicates(ids []string) []string {
	seen := map[string]int{}
	for _, id := range ids {
		seen[id]++
	}
	var dupes []string
	for id, count := range seen {
		if count > 1 {
			dupes = append(dupes, id)
		}
	}
	sort.Strings(dupes)
	return dupes
}

func pyList(items []string) string {
	quoted := make([]string, len(items))
	for i, item := range items {
		quoted[i] = "'" + item + "'"
	}
	return "[" + strings.Join(quoted, ", ") + "]"
}

func ValidateRegistry(doc map[string]any) (RegistrySummary, error) {
	cases, casesIsList := doc["cases"].([]any)
	amendments, amendmentsPresent := doc["amendmentCases"]
	if !amendmentsPresent {
		amendments = []any{}
	}
	if !casesIsList || len(cases) == 0 {
		return RegistrySummary{}, drift("canon registry cases: zero-count denominator")
	}
	if len(cases) == product.StaleCaseCount {
		return RegistrySummary{}, drift("canon registry cases: stale %d-count denominator; expected %d retained canon IDs", product.StaleCaseCount, product.CaseCount)
	}
	var ids []string
	for i, row := range cases {
		id, object, ok := idOf(row)
		if !ok {
			return RegistrySummary{}, drift("canon registry cases[%d]: missing id", i)
		}
		if truthy(object["skip"]) || truthy(object["skipped"]) {
			return RegistrySummary{}, drift("canon registry cases: id '%s' marked skipped", id)
		}
		ids = append(ids, id)
	}
	if dupes := duplicates(ids); len(dupes) > 0 {
		return RegistrySummary{}, drift("canon registry cases: duplicate id(s) %s", pyList(dupes))
	}
	amendmentList, ok := amendments.([]any)
	if !ok {
		return RegistrySummary{}, drift("canon registry amendmentCases: not a list")
	}
	var amendIDs []string
	for i, row := range amendmentList {
		id, object, ok := idOf(row)
		if !ok {
			return RegistrySummary{}, drift("canon registry amendmentCases[%d]: missing id", i)
		}
		if truthy(object["skip"]) || truthy(object["skipped"]) {
			return RegistrySummary{}, drift("canon registry amendmentCases: id '%s' marked skipped", id)
		}
		amendIDs = append(amendIDs, id)
	}
	if dupes := duplicates(amendIDs); len(dupes) > 0 {
		return RegistrySummary{}, drift("canon registry amendmentCases: duplicate id(s) %s", pyList(dupes))
	}
	if len(amendIDs) != product.AmendmentCount {
		return RegistrySummary{}, drift("canon registry amendmentCases: expected %d rows (%s), found %d", product.AmendmentCount, product.AmendmentRange, len(amendIDs))
	}
	return RegistrySummary{CaseCount: len(ids), AmendmentCount: len(amendIDs), CaseIDs: ids, AmendmentIDs: amendIDs}, nil
}

func LookupCase(doc map[string]any, caseID string) (map[string]any, string, error) {
	if _, err := ValidateRegistry(doc); err != nil {
		return nil, "", err
	}
	type match struct {
		family string
		row    map[string]any
	}
	var matches []match
	for _, row := range doc["cases"].([]any) {
		if object := asMap(row); object["id"] == caseID {
			matches = append(matches, match{"case", object})
		}
	}
	if amendments, ok := doc["amendmentCases"].([]any); ok {
		for _, row := range amendments {
			if object := asMap(row); object["id"] == caseID {
				matches = append(matches, match{"amendment", object})
			}
		}
	}
	if len(matches) == 0 {
		return nil, "", drift("canon registry: unknown case id '%s'", caseID)
	}
	if len(matches) > 1 {
		return nil, "", drift("canon registry: id '%s' resolves to %d rows", caseID, len(matches))
	}
	return matches[0].row, matches[0].family, nil
}

func Gate(live Inventory, baselinePath string) error {
	if !live.SourceAvailable {
		return drift(product.SourceUnavailableReport, live.SourceUnavailble)
	}
	data, err := os.ReadFile(baselinePath)
	if err != nil {
		return drift("no baseline at %s; run `capture --write-baseline` under review to record the current surface first.", baselinePath)
	}
	var base map[string]map[string]any
	if err := json.Unmarshal(data, &base); err != nil {
		return err
	}
	var driftKeys []string
	for key, digest := range map[string]string{"openapi": live.OpenAPIDigest, "cli": live.CLIDigest, "slash": live.SlashDigest} {
		if stringOf(base[key]["digest"]) != digest {
			driftKeys = append(driftKeys, key)
		}
	}
	sort.Strings(driftKeys)
	order := map[string]int{"openapi": 0, "cli": 1, "slash": 2}
	sort.Slice(driftKeys, func(i, j int) bool { return order[driftKeys[i]] < order[driftKeys[j]] })
	if expected := stringOf(base["openapi"]["schema_digest"]); expected != "" && live.SchemaDigest != expected {
		driftKeys = append(driftKeys, "openapi.schemas")
	}
	if len(driftKeys) > 0 {
		return drift("inventory drift in %s; reconcile the plan and re-baseline under review before testing.", pyList(driftKeys))
	}
	return nil
}
