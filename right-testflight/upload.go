package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/md5"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"
)

const appleAPI = "https://api.appstoreconnect.apple.com"

// Apple talks to App Store Connect. The key stays in memory: it comes from the login keychain and is never written down.
type Apple struct {
	keyID, issuer string
	key           *ecdsa.PrivateKey
	api           string
	client        *http.Client
	storage       func(*url.URL) bool // whether a file part may go to this address
	poll          time.Duration
	patience      time.Duration
	say           func(string, ...any)
}

type item struct {
	ID            string                        `json:"id"`
	Attributes    map[string]any                `json:"attributes"`
	Relationships map[string]struct{ Data any } `json:"relationships"`
}

func (i item) text(name string) string { value, _ := i.Attributes[name].(string); return value }

var (
	keyIDShape  = regexp.MustCompile(`^[A-Z0-9]{10}$`)
	issuerShape = regexp.MustCompile(`^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$`)
)

// SignIn reads the App Store Connect key from the login keychain. Its errors name the keychain item, never a value.
func SignIn(say func(string, ...any)) (*Apple, error) {
	me, err := user.Current()
	if err != nil {
		return nil, err
	}
	read := func(service string) (string, error) {
		content, err := exec.Command("/usr/bin/security", "find-generic-password", "-a", me.Username, "-s", service, "-w").Output()
		if value := strings.TrimSpace(string(content)); err == nil && value != "" {
			return value, nil
		}
		return "", fmt.Errorf("%s is not in the login keychain, or the keychain is locked (it is over SSH)", service)
	}
	id, err := read("rightkit-asc-key-id")
	if err != nil {
		return nil, err
	}
	issuer, err := read("rightkit-asc-issuer-id")
	if err != nil {
		return nil, err
	}
	secret, err := read("rightkit-asc-api-key")
	if err != nil {
		return nil, err
	}
	if !keyIDShape.MatchString(id) || !issuerShape.MatchString(issuer) {
		return nil, errors.New("rightkit-asc-key-id or rightkit-asc-issuer-id in the login keychain does not have the right form")
	}
	key, err := parseKey(secret)
	if err != nil {
		return nil, err
	}
	return newApple(id, issuer, key, say), nil
}

func newApple(id, issuer string, key *ecdsa.PrivateKey, say func(string, ...any)) *Apple {
	return &Apple{keyID: id, issuer: issuer, key: key, api: appleAPI, storage: appleStorage, poll: 20 * time.Second, patience: 30 * time.Minute, say: say,
		client: &http.Client{Timeout: 30 * time.Minute, CheckRedirect: func(*http.Request, []*http.Request) error { return errors.New("a redirect is not followed") }}}
}

func parseKey(secret string) (*ecdsa.PrivateKey, error) {
	bad := errors.New("rightkit-asc-api-key in the login keychain is not an App Store Connect key")
	var der []byte
	if block, _ := pem.Decode([]byte(secret)); block != nil {
		der = block.Bytes
	} else if decoded, err := base64.StdEncoding.DecodeString(secret); err == nil {
		der = decoded
	}
	parsed, err := x509.ParsePKCS8PrivateKey(der)
	if err != nil {
		return nil, bad
	}
	key, ok := parsed.(*ecdsa.PrivateKey)
	if !ok || key.Curve != elliptic.P256() {
		return nil, bad
	}
	return key, nil
}

// ReadBuild opens a finished folder and checks the app in it against testflight.json.
func ReadBuild(folder string) (*Build, error) {
	content, err := os.ReadFile(filepath.Join(folder, buildFile))
	if err != nil {
		return nil, err
	}
	b := &Build{}
	if err := json.Unmarshal(content, b); err != nil {
		return nil, fmt.Errorf("%s: %w", buildFile, err)
	}
	if b.File == "" || b.File != filepath.Base(b.File) || b.BundleID == "" || b.Version == "" || b.Number == "" || len(b.Groups) == 0 {
		return nil, fmt.Errorf("%s is not complete", buildFile)
	}
	size, sum, _, err := hashes(filepath.Join(folder, b.File))
	if err == nil && (size != b.Size || sum != b.SHA256) {
		err = fmt.Errorf("%s is not the file that %s describes", b.File, buildFile)
	}
	return b, err
}

// Upload sends the build, waits until Apple has processed it, and gives it to its groups. After a failure, run it again: what is done
// already is not done twice.
func (a *Apple) Upload(folder string, b *Build) error {
	apps, _, err := a.list("/v1/apps?" + url.Values{"filter[bundleId]": {b.BundleID}, "limit": {"200"}}.Encode())
	if err != nil {
		return err
	}
	apps = slices.DeleteFunc(apps, func(app item) bool { return app.text("bundleId") != b.BundleID })
	if len(apps) != 1 {
		return fmt.Errorf("App Store Connect has %d apps for %s, not one", len(apps), b.BundleID)
	}
	app := apps[0].ID
	groups, err := a.groups(app, b.Groups) // a wrong name must show before the upload, not after it
	if err != nil {
		return err
	}
	if err := a.send(app, filepath.Join(folder, b.File), b); err != nil {
		return err
	}
	build, err := a.processed(app, b)
	if err != nil {
		return err
	}
	for _, group := range groups {
		if err := a.give(group, build, b); err != nil {
			return err
		}
	}
	if b.BetaReview {
		return a.review(build)
	}
	return nil
}

func (a *Apple) groups(app string, names []string) ([]item, error) {
	all, _, err := a.list("/v1/apps/" + url.PathEscape(app) + "/betaGroups?limit=200")
	if err != nil {
		return nil, err
	}
	if slices.Equal(names, []string{"*"}) {
		if len(all) == 0 {
			return nil, errors.New("the app has no TestFlight groups")
		}
		return all, nil
	}
	var chosen []item
	for _, name := range names {
		at := slices.IndexFunc(all, func(group item) bool { return group.text("name") == name })
		if at < 0 {
			return nil, fmt.Errorf("the app has no TestFlight group %q", name)
		}
		chosen = append(chosen, all[at])
	}
	return chosen, nil
}

func uploadState(i item) string {
	state, _ := i.Attributes["state"].(map[string]any)
	name, _ := state["state"].(string)
	return name
}

// send reserves the upload, sends the parts and tells Apple they are complete. An upload that Apple holds already for this version and
// build is finished instead: Xcode registers an empty one while it exports.
func (a *Apple) send(app, path string, b *Build) error {
	all, _, err := a.list("/v1/apps/" + url.PathEscape(app) + "/buildUploads?limit=200")
	if err != nil {
		return err
	}
	all = slices.DeleteFunc(all, func(i item) bool {
		return i.text("cfBundleShortVersionString") != b.Version || i.text("cfBundleVersion") != b.Number || (i.text("platform") != "" && i.text("platform") != "IOS")
	})
	if len(all) > 1 {
		return fmt.Errorf("App Store Connect holds %d uploads for %s (%s); delete the extra ones there", len(all), b.Version, b.Number)
	}
	if len(all) == 0 {
		made, err := a.create("/v1/buildUploads", "buildUploads", map[string]any{"cfBundleShortVersionString": b.Version, "cfBundleVersion": b.Number, "platform": "IOS"}, "app", "apps", app)
		if err != nil {
			return err
		}
		all = []item{made}
	}
	upload := all[0].ID
	if state := uploadState(all[0]); state == "" || state == "AWAITING_UPLOAD" {
		if err := a.sendFile(upload, path, b); err != nil {
			return err
		}
	}
	return a.until("the upload to be accepted", func() (bool, error) {
		now, err := a.get("/v1/buildUploads/" + url.PathEscape(upload))
		if err != nil {
			return false, err
		}
		if uploadState(now) == "FAILED" {
			return false, fmt.Errorf("Apple refused the upload, and its build number is used up: archive again. It said: %s", reasons(now))
		}
		return uploadState(now) == "COMPLETE", nil
	})
}

func reasons(i item) string {
	state, _ := i.Attributes["state"].(map[string]any)
	list, _ := state["errors"].([]any)
	var said []string
	for _, entry := range list {
		if fields, ok := entry.(map[string]any); ok {
			for _, name := range []string{"description", "message", "code"} {
				if text, _ := fields[name].(string); text != "" {
					said = append(said, text)
					break
				}
			}
		}
	}
	return strings.Join(said, "; ")
}

type part struct {
	Method         string `json:"method"`
	URL            string `json:"url"`
	Offset         int64  `json:"offset"`
	Length         int64  `json:"length"`
	RequestHeaders []struct {
		Name  string `json:"name"`
		Value string `json:"value"`
	} `json:"requestHeaders"`
}

func (a *Apple) sendFile(upload, path string, b *Build) error {
	_, _, sum, err := hashes(path)
	if err != nil {
		return err
	}
	files, _, err := a.list("/v1/buildUploads/" + url.PathEscape(upload) + "/buildUploadFiles")
	if err != nil {
		return err
	}
	var file item
	switch len(files) {
	case 0:
		file, err = a.create("/v1/buildUploadFiles", "buildUploadFiles", map[string]any{"assetType": "ASSET", "fileName": b.File, "fileSize": b.Size, "uti": "com.apple.ipa"}, "buildUpload", "buildUploads", upload)
		if err != nil {
			return err
		}
	case 1:
		file = files[0]
		if size, _ := file.Attributes["fileSize"].(float64); file.text("fileName") != b.File || int64(size) != b.Size {
			return fmt.Errorf("App Store Connect holds another file (%s) for this build; archive again", file.text("fileName"))
		}
	default:
		return fmt.Errorf("App Store Connect holds %d files for this build; archive again", len(files))
	}
	if delivery, _ := file.Attributes["assetDeliveryState"].(map[string]any); delivery["state"] == "UPLOAD_COMPLETE" || delivery["state"] == "COMPLETE" {
		return nil
	}
	content, err := json.Marshal(file.Attributes["uploadOperations"])
	if err != nil {
		return err
	}
	var parts []part
	if err := json.Unmarshal(content, &parts); err != nil {
		return err
	}
	if err := a.checkParts(parts, b.Size); err != nil {
		return err
	}
	source, err := os.Open(path)
	if err != nil {
		return err
	}
	defer source.Close()
	for i, p := range parts {
		a.say("part %d of %d", i+1, len(parts))
		if err := a.put(p, source); err != nil {
			return fmt.Errorf("part %d of %d: %w", i+1, len(parts), err)
		}
	}
	return a.call(http.MethodPatch, "/v1/buildUploadFiles/"+url.PathEscape(file.ID), map[string]any{"data": map[string]any{"type": "buildUploadFiles", "id": file.ID,
		"attributes": map[string]any{"uploaded": true, "sourceFileChecksums": map[string]any{"file": map[string]any{"hash": sum, "algorithm": "MD5"}}}}}, nil)
}

func appleStorage(to *url.URL) bool {
	host := strings.ToLower(to.Hostname())
	return to.Scheme == "https" && to.User == nil && (strings.HasSuffix(host, ".blobstore.apple.com") || strings.HasSuffix(host, ".object-storage.apple.com"))
}

// checkParts wants the parts to cover the file exactly, and to go to Apple's storage and nowhere else.
func (a *Apple) checkParts(parts []part, size int64) error {
	slices.SortFunc(parts, func(x, y part) int { return int(min(1, max(-1, x.Offset-y.Offset))) })
	var end int64
	for _, p := range parts {
		to, err := url.Parse(p.URL)
		if err != nil || p.Method != http.MethodPut || !a.storage(to) {
			return errors.New("a part of the upload would not go to Apple's storage")
		}
		for _, header := range p.RequestHeaders {
			if slices.Contains([]string{"authorization", "cookie", "proxy-authorization"}, strings.ToLower(header.Name)) {
				return fmt.Errorf("a part of the upload asks for the %s header", header.Name)
			}
		}
		if p.Offset != end || p.Length < 1 {
			break
		}
		end += p.Length
	}
	if end != size || size == 0 {
		return errors.New("the parts Apple asked for do not cover the file exactly")
	}
	return nil
}

func (a *Apple) put(p part, source io.ReaderAt) error {
	return a.retry(func() (bool, error) {
		request, err := http.NewRequest(http.MethodPut, p.URL, io.NewSectionReader(source, p.Offset, p.Length))
		if err != nil {
			return false, errors.New("its address is not valid")
		}
		request.ContentLength = p.Length
		for _, header := range p.RequestHeaders {
			request.Header.Set(header.Name, header.Value)
		}
		response, err := a.client.Do(request)
		if err != nil {
			return true, errors.New("it could not be sent") // the error itself would show the signed address
		}
		defer response.Body.Close()
		if response.StatusCode/100 == 2 {
			return false, nil
		}
		return again(response.StatusCode), fmt.Errorf("Apple's storage answered %d", response.StatusCode)
	})
}

func (a *Apple) processed(app string, b *Build) (string, error) {
	path := "/v1/builds?" + url.Values{"filter[app]": {app}, "filter[version]": {b.Number}, "include": {"preReleaseVersion"}, "limit": {"200"}}.Encode()
	var build string
	err := a.until("Apple to process the build", func() (bool, error) {
		builds, included, err := a.list(path)
		if err != nil {
			return false, err
		}
		versions := map[string]string{}
		for _, version := range included {
			versions[version.ID] = version.text("version")
		}
		builds = slices.DeleteFunc(builds, func(i item) bool {
			version, _ := i.Relationships["preReleaseVersion"].Data.(map[string]any)
			id, _ := version["id"].(string)
			return i.text("version") != b.Number || versions[id] != b.Version
		})
		if len(builds) > 1 {
			return false, fmt.Errorf("App Store Connect has %d builds %s (%s)", len(builds), b.Version, b.Number)
		}
		if len(builds) == 0 {
			return false, nil
		}
		build = builds[0].ID
		state := builds[0].text("processingState")
		if state == "FAILED" || state == "INVALID" {
			return false, fmt.Errorf("Apple could not process the build: %s", state)
		}
		return state == "VALID", nil
	})
	return build, err
}

func (a *Apple) give(group item, build string, b *Build) error {
	path := "/v1/betaGroups/" + url.PathEscape(group.ID) + "/relationships/builds"
	has := func() (bool, error) {
		builds, _, err := a.list(path + "?limit=200")
		return slices.ContainsFunc(builds, func(i item) bool { return i.ID == build }), err
	}
	there, err := has()
	if err != nil {
		return err
	}
	if !there && group.Attributes["hasAccessToAllBuilds"] != true {
		if err := a.call(http.MethodPost, path, map[string]any{"data": []any{map[string]any{"type": "builds", "id": build}}}, nil); err != nil {
			return fmt.Errorf("the group %s: %w", group.text("name"), err)
		}
	}
	if err := a.until("the group "+group.text("name")+" to have the build", has); err != nil {
		return err
	}
	a.say("%s has %s (%s)", group.text("name"), b.Version, b.Number)
	return nil
}

// review asks Apple for the review outside testers need, unless it was asked for or given already.
func (a *Apple) review(build string) error {
	path := "/v1/betaAppReviewSubmissions?" + url.Values{"filter[build]": {build}, "limit": {"200"}}.Encode()
	requested := false
	return a.until("the build to be ready for Apple's review", func() (bool, error) {
		asked, _, err := a.list(path)
		if err != nil {
			return false, err
		}
		for _, submission := range asked {
			if state := submission.text("betaReviewState"); state == "REJECTED" {
				return false, errors.New("Apple rejected the build for outside testers")
			}
		}
		if len(asked) > 0 {
			a.say("Apple's review: %s", asked[0].text("betaReviewState"))
			return true, nil
		}
		detail, err := a.get("/v1/builds/" + url.PathEscape(build) + "/buildBetaDetail")
		if err != nil {
			return false, err
		}
		switch state := detail.text("externalBuildState"); state {
		case "WAITING_FOR_BETA_REVIEW", "IN_BETA_REVIEW", "READY_FOR_BETA_TESTING", "IN_BETA_TESTING", "BETA_APPROVED":
			a.say("Apple's review: %s", state)
			return true, nil
		case "PROCESSING":
			return false, nil
		case "READY_FOR_BETA_SUBMISSION":
			if requested {
				return false, nil // asked once; Apple does not show it yet
			}
			requested = true
			_, err := a.create("/v1/betaAppReviewSubmissions", "betaAppReviewSubmissions", nil, "build", "builds", build)
			return false, err
		default:
			return false, fmt.Errorf("the build cannot go to outside testers: %s", state)
		}
	})
}

func (a *Apple) until(what string, done func() (bool, error)) error {
	for end := time.Now().Add(a.patience); ; time.Sleep(a.poll) {
		ready, err := done()
		if ready || err != nil {
			return err
		}
		if time.Now().After(end) {
			return fmt.Errorf("gave up waiting for %s after %s; run the same command again to go on", what, a.patience)
		}
	}
}

func (a *Apple) get(path string) (item, error) {
	var answer struct{ Data item }
	err := a.call(http.MethodGet, path, nil, &answer)
	return answer.Data, err
}

func (a *Apple) list(path string) (all, included []item, err error) {
	for pages := 0; path != ""; pages++ {
		var page struct {
			Data, Included []item
			Links          struct{ Next string }
		}
		if pages == 100 {
			return nil, nil, errors.New("App Store Connect's list does not end")
		}
		if err := a.call(http.MethodGet, path, nil, &page); err != nil {
			return nil, nil, err
		}
		all, included = append(all, page.Data...), append(included, page.Included...)
		next, ours := strings.CutPrefix(page.Links.Next, a.api)
		if page.Links.Next != "" && (!ours || !strings.HasPrefix(next, "/")) {
			return nil, nil, errors.New("App Store Connect's list goes on at another address")
		}
		path = next
	}
	return all, included, nil
}

func (a *Apple) create(path, kind string, attributes map[string]any, relation, relatedKind, related string) (item, error) {
	data := map[string]any{"type": kind, "relationships": map[string]any{relation: map[string]any{"data": map[string]any{"type": relatedKind, "id": related}}}}
	if attributes != nil {
		data["attributes"] = attributes
	}
	var answer struct{ Data item }
	err := a.call(http.MethodPost, path, map[string]any{"data": data}, &answer)
	if err == nil && answer.Data.ID == "" {
		err = fmt.Errorf("App Store Connect made no %s", kind)
	}
	return answer.Data, err
}

// call repeats only what can be repeated safely: reading, and the final PATCH.
func (a *Apple) call(method, path string, body, answer any) error {
	content, err := json.Marshal(body)
	if err != nil {
		return err
	}
	where, _, _ := strings.Cut(path, "?")
	return a.retry(func() (bool, error) {
		token, err := a.token(time.Now())
		if err != nil {
			return false, err
		}
		request, err := http.NewRequest(method, a.api+path, nil)
		if err != nil {
			return false, err
		}
		if body != nil {
			request.Body, request.ContentLength = io.NopCloser(bytes.NewReader(content)), int64(len(content))
			request.Header.Set("Content-Type", "application/json")
		}
		request.Header.Set("Authorization", "Bearer "+token)
		response, err := a.client.Do(request)
		if err != nil {
			return method != http.MethodPost, fmt.Errorf("App Store Connect %s %s: %w", method, where, err)
		}
		defer response.Body.Close()
		said, err := io.ReadAll(io.LimitReader(response.Body, 32<<20))
		if err != nil {
			return method == http.MethodGet, err
		}
		if response.StatusCode/100 != 2 {
			var problem struct {
				Errors []struct{ Title, Detail string }
			}
			_ = json.Unmarshal(said, &problem) // an answer that is no JSON leaves the status to speak
			var details []string
			for _, e := range problem.Errors {
				details = append(details, e.Title+": "+e.Detail)
			}
			return method != http.MethodPost && again(response.StatusCode), fmt.Errorf("App Store Connect %s %s answered %d %s", method, where, response.StatusCode, strings.Join(details, "; "))
		}
		if answer == nil {
			return false, nil
		}
		return false, json.Unmarshal(said, answer)
	})
}

func again(status int) bool { return status == http.StatusTooManyRequests || status >= 500 }

func (a *Apple) retry(try func() (again bool, err error)) error {
	for attempt := 1; ; attempt++ {
		more, err := try()
		if err == nil || !more || attempt == 5 {
			return err
		}
		time.Sleep(a.poll / 4 * time.Duration(attempt))
	}
}

// token signs in for ten minutes. Apple takes at most twenty.
func (a *Apple) token(now time.Time) (string, error) {
	head, err := json.Marshal(map[string]string{"alg": "ES256", "kid": a.keyID, "typ": "JWT"})
	if err != nil {
		return "", err
	}
	claims, err := json.Marshal(map[string]any{"iss": a.issuer, "iat": now.Unix(), "exp": now.Add(10 * time.Minute).Unix(), "aud": "appstoreconnect-v1"})
	if err != nil {
		return "", err
	}
	text := base64.RawURLEncoding.EncodeToString(head) + "." + base64.RawURLEncoding.EncodeToString(claims)
	sum := sha256.Sum256([]byte(text))
	r, s, err := ecdsa.Sign(rand.Reader, a.key, sum[:])
	if err != nil {
		return "", err
	}
	signature := make([]byte, 64)
	r.FillBytes(signature[:32])
	s.FillBytes(signature[32:])
	return text + "." + base64.RawURLEncoding.EncodeToString(signature), nil
}

func hashes(path string) (size int64, sha, md string, err error) {
	file, err := os.Open(path)
	if err != nil {
		return 0, "", "", err
	}
	defer file.Close()
	long, short := sha256.New(), md5.New()
	size, err = io.Copy(io.MultiWriter(long, short), file)
	return size, hex.EncodeToString(long.Sum(nil)), hex.EncodeToString(short.Sum(nil)), err
}
