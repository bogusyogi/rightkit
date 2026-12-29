package r2upload

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"time"
)

// Service is where a release goes. NewService gives the real one; tests give their own addresses.
type Service struct {
	Client     *http.Client
	R2         string
	Cloudflare string
	API        string
	Public     string
	GitHub     string
	GH         func(args ...string) ([]byte, error)
	Token      func(name string) (string, error)
	Wait       func(time.Duration)
	Verify     func(*Plan) error // nil is VerifySignedRelease
}

func NewService() *Service {
	client := &http.Client{CheckRedirect: followGitHub}
	return &Service{Client: client, R2: "https://" + account + ".r2.cloudflarestorage.com", Cloudflare: "https://api.cloudflare.com/client/v4",
		API: apiOrigin, Public: publicBase, GitHub: gitHub, GH: RunGH, Token: ReadToken, Wait: time.Sleep}
}

// Result says what is, or would be, uploaded.
type Result struct {
	Status string   `json:"status"` // would-publish, already-published, published, or a draft that waits for the other system
	Upload []string `json:"upload"` // the keys whose bytes differ from the package
	ID     string   `json:"registrationId,omitempty"`
}

type live struct {
	host   string
	status struct {
		Schema        int
		Platform      string
		PatchVersion  *string
		UpdateVersion *string
	}
	latest *struct {
		Tier      Tier
		Version   string
		Platforms map[string]updaterForHost
	}
}

// Publish uploads the plan and registers it. With apply false it only reads. Running it again after any failure is
// safe: what is already right is skipped, and a customer sees the new version only after registration.
func (s *Service) Publish(plan *Plan, apply bool) (*Result, error) {
	if err := CheckNoQACode(plan); err != nil {
		return nil, fmt.Errorf("not uploaded: %w", err)
	}
	verify := s.Verify
	if verify == nil {
		verify = VerifySignedRelease
	}
	if err := verify(plan); err != nil {
		return nil, fmt.Errorf("not uploaded: %w", err)
	}
	if plan.Repository != "" {
		return s.publishGitHub(plan, apply)
	}
	token, err := s.Token("cloudflare")
	if err != nil {
		return nil, err
	}
	access, err := r2Keys(s.Client, s.Cloudflare, token)
	if err != nil {
		return nil, err
	}
	release := ""
	if apply && plan.Body != nil {
		// Before the first byte goes up, not after the last.
		if release, err = s.Token("release"); err != nil {
			return nil, err
		}
	}
	store := &storage{client: s.Client, endpoint: s.R2, bucket: plan.Bucket, keys: access, wait: s.Wait}
	feed, err := s.feed(plan)
	if err != nil {
		return nil, err
	}
	published, err := alreadyLive(plan, feed)
	if err != nil {
		return nil, err
	}
	result := &Result{Status: "would-publish", Upload: []string{}}
	before := make([]string, len(plan.Objects))
	for i, object := range plan.Objects {
		if before[i], err = store.etag(object.Key); err != nil {
			return nil, err
		}
		if before[i] == object.etag {
			continue
		}
		if published {
			return nil, fmt.Errorf("%s %s is already live with different files; release a new version instead", plan.App, plan.Version)
		}
		if before[i] != "" && object.Immutable {
			return nil, fmt.Errorf("%s already holds a different file, and a versioned file never changes", object.Key)
		}
		result.Upload = append(result.Upload, object.Key)
	}
	if published || (plan.Body == nil && len(result.Upload) == 0) {
		result.Status = "already-published"
		return result, s.checkDownloads(plan)
	}
	if !apply {
		return result, nil
	}
	for i, object := range plan.Objects {
		if before[i] == object.etag {
			continue
		}
		// What R2 holds decides, not its answer: when the first try arrived but its answer was lost, the repeat is refused.
		putErr := store.put(object, before[i])
		if now, err := store.etag(object.Key); err != nil || now != object.etag {
			return nil, fmt.Errorf("%s is not uploaded and nothing was registered; run the same command again: %v", object.Key, errors.Join(putErr, err))
		}
	}
	if plan.Body != nil {
		if result.ID, err = s.register(plan, release); err != nil {
			return nil, fmt.Errorf("the files are uploaded, but the update service did not confirm the release: %w; run the same command again", err)
		}
		if feed, err = s.feed(plan); err != nil {
			return nil, err
		}
		if ok, err := alreadyLive(plan, feed); err != nil || !ok {
			return nil, fmt.Errorf("registered, but customers are not offered %s yet (%v); run the same command again to check", plan.Version, err)
		}
	}
	result.Status = "published"
	return result, s.checkDownloads(plan)
}

func (s *Service) feed(plan *Plan) ([]live, error) {
	if plan.Body == nil {
		return nil, nil
	}
	var out []live
	for host := range plan.Body.Manifest.Platforms {
		one := live{host: host}
		base, query := s.API+"/v1/apps/"+plan.App+"/releases/", "?platform="+url.QueryEscape(host)
		if err := getJSON(s.Client, base+"status.json"+query, "", &one.status); err != nil {
			return nil, err
		}
		if one.status.Schema != 1 || one.status.Platform != plan.Body.Platform {
			return nil, fmt.Errorf("the update service gave an unknown status for %s", host)
		}
		err := getJSON(s.Client, base+"latest.json"+query, "", &one.latest)
		var answer *statusError
		if err != nil && !(errors.As(err, &answer) && answer.status == http.StatusNoContent) {
			return nil, err
		}
		out = append(out, one)
	}
	return out, nil
}

// alreadyLive says whether customers already get this version, and refuses to put an older one over a newer one.
func alreadyLive(plan *Plan, feed []live) (bool, error) {
	same := 0
	for _, one := range feed {
		current := one.status.PatchVersion
		if plan.Tier == Update {
			current = one.status.UpdateVersion
		}
		versions := []string{}
		if current != nil {
			versions = append(versions, *current)
		}
		if plan.Tier == Patch && one.latest != nil {
			versions = append(versions, one.latest.Version)
		}
		for _, version := range versions {
			if version != plan.Version && !older(version, plan.Version) {
				return false, fmt.Errorf("%s %s is live; %s is not newer", plan.App, version, plan.Version)
			}
		}
		if current == nil || *current != plan.Version {
			continue
		}
		if plan.Tier == Patch && (one.latest == nil || one.latest.Version != plan.Version || one.latest.Platforms[one.host] != plan.Body.Manifest.Platforms[one.host]) {
			return false, fmt.Errorf("%s %s is live on %s with a different address or signature", plan.App, plan.Version, one.host)
		}
		same++
	}
	return len(feed) > 0 && same == len(feed), nil
}

// older compares the three numbers only: 1.2.3-rc.1 against 1.2.3 is not decided, so it is not "older".
func older(a, b string) bool {
	numbers := func(v string) []int {
		out := []int{}
		v, _, _ = strings.Cut(v, "+")
		v, _, _ = strings.Cut(v, "-")
		for _, part := range strings.Split(v, ".") {
			n, err := strconv.Atoi(part)
			if err != nil {
				return nil
			}
			out = append(out, n)
		}
		return out
	}
	x, y := numbers(a), numbers(b)
	return len(x) == 3 && len(y) == 3 && slices.Compare(x, y) < 0
}

func (s *Service) register(plan *Plan, token string) (string, error) {
	body, err := json.Marshal(plan.Body)
	if err != nil {
		return "", err
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, s.API+plan.Route, bytes.NewReader(body))
	if err != nil {
		return "", err
	}
	request.Header.Set("Authorization", "Bearer "+token)
	request.Header.Set("Content-Type", "application/json")
	response, err := s.Client.Do(request)
	if err != nil {
		return "", err
	}
	defer response.Body.Close()
	if response.StatusCode/100 != 2 {
		return "", &statusError{what: plan.Route, status: response.StatusCode}
	}
	var answer struct{ ID string }
	if err := json.NewDecoder(response.Body).Decode(&answer); err != nil || answer.ID == "" {
		return "", errors.New("its answer named no release")
	}
	return answer.ID, nil
}

// checkDownloads fetches a public release the way a customer does.
func (s *Service) checkDownloads(plan *Plan) error {
	if plan.Tier != Patch {
		return nil
	}
	for _, object := range plan.Objects {
		if err := s.checkDownloadAt(s.Public+"/"+escapePath(object.Key), object.SHA256); err != nil {
			return fmt.Errorf("the public download of %s is wrong: %w", object.Key, err)
		}
	}
	return nil
}

func (s *Service) checkDownloadAt(address, want string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, address, nil)
	if err != nil {
		return err
	}
	request.Header.Set("Cache-Control", "no-cache")
	response, err := s.Client.Do(request)
	if err != nil {
		return err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return fmt.Errorf("HTTP %d", response.StatusCode)
	}
	sum := sha256.New()
	if _, err := io.Copy(sum, response.Body); err != nil {
		return err
	}
	if hex.EncodeToString(sum.Sum(nil)) != want {
		return errors.New("it is not the packaged file")
	}
	return nil
}
