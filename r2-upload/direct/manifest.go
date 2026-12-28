package direct

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"
)

const (
	manifestName  = "release-manifest.json"
	checksumsName = "checksums.json"
	catalogName   = "release-manifest.cat"
	signatureName = "release-manifest.sig"
	catalogSigner = "azure-artifact-signing-damned-ventures-v1"
)

// The names and the order of the fields here are what installers already on people's machines read. Do not change one.

func sum(content []byte) string { return fmt.Sprintf("%x", sha256.Sum256(content)) }

func compact(value any) string {
	var out bytes.Buffer
	encoder := json.NewEncoder(&out)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(value); err != nil {
		panic(err) // only strings, numbers, lists and maps are given to it
	}
	return strings.TrimSuffix(out.String(), "\n")
}

type moments struct{ started, finished, listed time.Time }

type packed struct {
	target, name, sha256 string
	size                 int
}

// evidence is what the installers fetch with an archive: where it came from, and what it holds. Both only name the archive.
func (j *Job) evidence(a packed, when moments) (provenance, sbom string) {
	at := func(t time.Time) string { return t.UTC().Format("2006-01-02T15:04:05.000Z") }
	about := map[string]any{"product": j.Config.Product, "version": j.Version, "target": a.target, "sourceCommit": j.Commit}
	about["files"] = []any{map[string]any{"name": a.name, "sha256": a.sha256, "size": a.size}}
	id := []byte(sum([]byte(compact(about)))[:32])
	variant, _ := strconv.ParseUint(string(id[16]), 16, 8)
	id[12], id[16] = '5', "89ab"[variant&3]
	uuid := fmt.Sprintf("%s-%s-%s-%s-%s", id[:8], id[8:12], id[12:16], id[16:20], id[20:])
	delete(about, "files")
	about["statementSubjects"] = []any{map[string]any{"name": a.name, "digest": map[string]any{"sha256": a.sha256}}}
	about["startedAt"], about["finishedAt"] = at(when.started), at(when.finished)
	values := strings.NewReplacer("@PRODUCT@", j.Config.Product, "@VERSION@", j.Version, "@TARGET@", a.target, "@COMMIT@", j.Commit,
		"@REPOSITORY@", j.Config.Repository, "@NAME@", a.name, "@SHA@", a.sha256, "@SIZE@", strconv.Itoa(a.size), "@UUID@", uuid,
		"@RUN@", sum([]byte(compact(about))), "@STARTED@", at(when.started), "@FINISHED@", at(when.finished), "@LISTED@", at(when.listed))
	return values.Replace(provenanceText), values.Replace(sbomText)
}

const provenanceText = `{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"@NAME@","digest":{"sha256":"@SHA@"}}],` +
	`"predicateType":"https://slsa.dev/provenance/v1","predicate":{"buildDefinition":{"buildType":"https://orthiclabs.com/rightkit/release/direct-bootstrap/v1",` +
	`"externalParameters":{"product":"@PRODUCT@","version":"@VERSION@","target":"@TARGET@"},"internalParameters":{},` +
	`"resolvedDependencies":[{"uri":"git+https://github.com/@REPOSITORY@@@COMMIT@","digest":{"gitCommit":"@COMMIT@"}}]},` +
	`"runDetails":{"builder":{"id":"https://orthiclabs.com/rightkit/release"},"metadata":{"invocationId":"urn:sha256:@RUN@",` +
	`"startedOn":"@STARTED@","finishedOn":"@FINISHED@"}}}}` + "\n"

const sbomText = `{
  "bomFormat": "CycloneDX",
  "specVersion": "1.6",
  "serialNumber": "urn:uuid:@UUID@",
  "version": 1,
  "metadata": {
    "timestamp": "@LISTED@",
    "component": {
      "type": "application",
      "name": "@PRODUCT@",
      "version": "@VERSION@",
      "bom-ref": "pkg:generic/@PRODUCT@@@VERSION@?target=@TARGET@",
      "properties": [
        {
          "name": "rightkit:target",
          "value": "@TARGET@"
        },
        {
          "name": "rightkit:sourceCommit",
          "value": "@COMMIT@"
        }
      ]
    }
  },
  "components": [
    {
      "type": "file",
      "name": "@NAME@",
      "bom-ref": "urn:sha256:@SHA@",
      "hashes": [
        {
          "alg": "SHA-256",
          "content": "@SHA@"
        }
      ],
      "properties": [
        {
          "name": "rightkit:sizeBytes",
          "value": "@SIZE@"
        }
      ]
    }
  ]
}
`

// writeManifest writes the evidence, checksums.json and release-manifest.json for the archives, which are in the order of targets.
func (j *Job) writeManifest(folder string, archives []packed, when func(target string) moments) error {
	base := "https://github.com/" + j.Config.Repository + "/releases/download/v" + j.Version + "/"
	files := map[string]string{}
	checksums, assets := map[string]string{}, []any{}
	for _, a := range archives {
		provenance, sbom := "provenance-"+a.target+".intoto.jsonl", "sbom-"+a.target+".cdx.json"
		files[provenance], files[sbom] = j.evidence(a, when(a.target))
		policy := map[string]string{"windows": "authenticode-valid", "macos": "developer-id-notarized", "linux": "manifest-sha256-only"}
		system, _, _ := strings.Cut(a.target, "-")
		checksums[a.name], checksums[provenance], checksums[sbom] = a.sha256, sum([]byte(files[provenance])), sum([]byte(files[sbom]))
		assets = append(assets, map[string]any{
			"target": a.target, "name": a.name, "url": base + a.name, "size": a.size, "sha256": a.sha256,
			"executablePath": j.Config.Targets[a.target], "nativeSignaturePolicy": policy[system],
			"provenanceName": provenance, "provenanceUrl": base + provenance, "provenanceSha256": checksums[provenance],
			"sbomName": sbom, "sbomUrl": base + sbom, "sbomSha256": checksums[sbom],
		})
	}
	files[checksumsName] = compact(map[string]any{"schemaVersion": 1, "algorithm": "sha256", "assets": checksums}) + "\n"
	files[manifestName] = compact(map[string]any{
		"schemaVersion": 1, "kind": "rightkit-direct-release-manifest", "product": j.Config.Product, "version": j.Version, "tag": "v" + j.Version,
		"sourceCommit": j.Commit, "minimumBootstrapVersion": j.Config.MinimumBootstrapVersion, "signingKeyId": catalogSigner,
		"signatureAlgorithm": "authenticode-catalog-sha256", "signatureProvider": "windows-authenticode-catalog", "signatureProviderVersion": 1,
		"checksumsSha256": sum([]byte(files[checksumsName])), "assets": assets,
	}) + "\n"
	for name, text := range files {
		if err := os.WriteFile(filepath.Join(folder, name), []byte(text), 0o644); err != nil {
			return err
		}
	}
	return nil
}
