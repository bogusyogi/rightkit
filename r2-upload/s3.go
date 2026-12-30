package r2upload

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"sort"
	"strings"
	"time"
)

const (
	account       = "03ae77ccd7a07bcbb2dcfde47fa7ba3a"
	multipartFrom = 200 << 20 // R2 refuses one request above 300 MiB
	partBytes     = 64 << 20
)

type keys struct{ id, secret string }

// storage is the R2 bucket of one plan.
type storage struct {
	client   *http.Client
	endpoint string
	bucket   string
	keys     keys
	wait     func(time.Duration)
}

// statusError is an answer from a server that was not a success.
type statusError struct {
	what   string
	status int
	code   string
}

func (e *statusError) Error() string {
	return strings.TrimSpace(fmt.Sprintf("%s: HTTP %d %s", e.what, e.status, e.code))
}

// open gives a bucket, with the S3 keys that R2 derives from the Cloudflare API token.
func (s *Service) open(bucket string) (*storage, error) {
	token, last := s.Token("cloudflare")
	if last != nil {
		return nil, last
	}
	for _, path := range []string{"/user/tokens/verify", "/accounts/" + account + "/tokens/verify"} {
		var answer struct {
			Success bool
			Result  struct{ ID, Status string }
		}
		last = getJSON(s.Client, s.Cloudflare+path, token, &answer)
		if last == nil && answer.Success && answer.Result.ID != "" && answer.Result.Status == "active" {
			sum := sha256.Sum256([]byte(token))
			return &storage{s.Client, s.R2, bucket, keys{answer.Result.ID, hex.EncodeToString(sum[:])}, s.Wait}, nil
		}
	}
	return nil, fmt.Errorf("Cloudflare did not accept the API token (%v)", last)
}

func getJSON(client *http.Client, address, token string, into any) error {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, address, nil)
	if err != nil {
		return err
	}
	request.Header.Set("Cache-Control", "no-cache")
	if token != "" {
		request.Header.Set("Authorization", "Bearer "+token)
	}
	response, err := client.Do(request)
	if err != nil {
		return err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return &statusError{what: request.URL.Path, status: response.StatusCode}
	}
	return json.NewDecoder(response.Body).Decode(into)
}

func hash(data []byte) string { sum := sha256.Sum256(data); return hex.EncodeToString(sum[:]) }

// escape is the percent-encoding AWS signatures use: everything but letters, digits and -._~.
func escape(text string) string { return strings.ReplaceAll(url.QueryEscape(text), "+", "%20") }

func escapePath(path string) string {
	parts := strings.Split(path, "/")
	for i := range parts {
		parts[i] = escape(parts[i])
	}
	return strings.Join(parts, "/")
}

// sign adds an AWS Signature Version 4 to a request.
func sign(request *http.Request, payloadHash, region string, k keys, now time.Time) {
	stamp := now.UTC().Format("20060102T150405Z")
	request.Header.Set("X-Amz-Date", stamp)
	request.Header.Set("X-Amz-Content-Sha256", payloadHash)
	headers := map[string]string{"host": request.URL.Host}
	for name := range request.Header {
		headers[strings.ToLower(name)] = strings.TrimSpace(request.Header.Get(name))
	}
	names := make([]string, 0, len(headers))
	for name := range headers {
		names = append(names, name)
	}
	sort.Strings(names)
	canonical := request.Method + "\n" + request.URL.EscapedPath() + "\n" + request.URL.RawQuery + "\n"
	for _, name := range names {
		canonical += name + ":" + headers[name] + "\n"
	}
	signed := strings.Join(names, ";")
	canonical += "\n" + signed + "\n" + payloadHash
	scope := stamp[:8] + "/" + region + "/s3/aws4_request"
	key := []byte("AWS4" + k.secret)
	for _, part := range []string{stamp[:8], region, "s3", "aws4_request", "AWS4-HMAC-SHA256\n" + stamp + "\n" + scope + "\n" + hash([]byte(canonical))} {
		mac := hmac.New(sha256.New, key)
		mac.Write([]byte(part))
		key = mac.Sum(nil)
	}
	request.Header.Set("Authorization", fmt.Sprintf("AWS4-HMAC-SHA256 Credential=%s/%s, SignedHeaders=%s, Signature=%x", k.id, scope, signed, key))
}

// send makes one request, and repeats it when the network or the server failed. query is already sorted and escaped.
func (s *storage) send(method, key, query string, body []byte, headers map[string]string) (http.Header, []byte, error) {
	address := s.endpoint + "/" + s.bucket + "/" + escapePath(key)
	if query != "" {
		address += "?" + query
	}
	var last error
	for attempt := range 4 {
		if attempt > 0 {
			s.wait(time.Second << attempt)
		}
		header, answer, err := s.once(method, address, body, headers)
		if err == nil {
			return header, answer, nil
		}
		last = fmt.Errorf("%s %s: %w", method, key, err)
		var refused *statusError
		if errors.As(err, &refused) && refused.status < 500 && refused.status != 429 && refused.status != 408 {
			break
		}
	}
	return nil, nil, last
}

func (s *storage) once(method, address string, body []byte, headers map[string]string) (http.Header, []byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, method, address, bytes.NewReader(body))
	if err != nil {
		return nil, nil, err
	}
	for name, value := range headers {
		request.Header.Set(name, value)
	}
	sign(request, hash(body), "auto", s.keys, time.Now())
	response, err := s.client.Do(request)
	if err != nil {
		return nil, nil, err
	}
	defer response.Body.Close()
	answer, err := io.ReadAll(io.LimitReader(response.Body, 1<<20))
	if err != nil {
		return nil, nil, err
	}
	var problem struct {
		XMLName xml.Name
		Code    string
	}
	_ = xml.Unmarshal(answer, &problem)
	// Completing a multipart upload can answer 200 with an error inside.
	if response.StatusCode/100 != 2 || problem.XMLName.Local == "Error" {
		status := response.StatusCode
		if status/100 == 2 {
			status = http.StatusBadGateway
		}
		return nil, nil, &statusError{what: "R2", status: status, code: problem.Code}
	}
	return response.Header, answer, nil
}

// etag gives the fingerprint of the object at a key, or "" when there is none.
func (s *storage) etag(key string) (string, error) {
	header, _, err := s.send(http.MethodHead, key, "", nil, nil)
	var refused *statusError
	if errors.As(err, &refused) && refused.status == http.StatusNotFound {
		return "", nil
	}
	if err != nil {
		return "", err
	}
	if tag := header.Get("ETag"); strings.HasPrefix(tag, `"`) {
		return tag, nil
	}
	return "", fmt.Errorf("R2 gave no fingerprint for %s", key)
}

// put writes an object only if the key still holds what we last saw there.
func (s *storage) put(o Object, previous string) error {
	condition := map[string]string{"If-None-Match": "*"}
	if previous != "" {
		condition = map[string]string{"If-Match": previous}
	}
	file, err := os.Open(o.file)
	if err != nil {
		return err
	}
	defer file.Close()
	if o.SizeBytes < multipartFrom {
		body, err := io.ReadAll(file)
		if err != nil {
			return err
		}
		if hash(body) != o.SHA256 {
			return fmt.Errorf("%s changed after it was checked", o.file)
		}
		_, _, err = s.send(http.MethodPut, o.Key, "", body, condition)
		return err
	}
	return s.putParts(o, file, condition)
}

type uploadedPart struct {
	PartNumber int
	ETag       string
}

func (s *storage) putParts(o Object, file io.Reader, condition map[string]string) (err error) {
	_, answer, err := s.send(http.MethodPost, o.Key, "uploads=", nil, nil)
	if err != nil {
		return err
	}
	var started struct{ UploadId string }
	if err := xml.Unmarshal(answer, &started); err != nil || started.UploadId == "" {
		return fmt.Errorf("R2 did not start the upload of %s", o.Key)
	}
	upload := "uploadId=" + escape(started.UploadId)
	defer func() {
		if err != nil {
			_, _, _ = s.send(http.MethodDelete, o.Key, upload, nil, nil)
		}
	}()
	whole := sha256.New()
	done := struct {
		XMLName xml.Name `xml:"CompleteMultipartUpload"`
		Part    []uploadedPart
	}{}
	buffer := make([]byte, partBytes)
	for left, number := o.SizeBytes, 1; left > 0; number++ {
		part := buffer[:min(left, partBytes)]
		if _, err := io.ReadFull(file, part); err != nil {
			return err
		}
		whole.Write(part)
		header, _, err := s.send(http.MethodPut, o.Key, fmt.Sprintf("partNumber=%d&%s", number, upload), part, nil)
		if err != nil {
			return err
		}
		done.Part = append(done.Part, uploadedPart{number, header.Get("ETag")})
		left -= int64(len(part))
	}
	if hex.EncodeToString(whole.Sum(nil)) != o.SHA256 {
		return fmt.Errorf("%s changed after it was checked", o.file)
	}
	body, err := xml.Marshal(done)
	if err != nil {
		return err
	}
	_, _, err = s.send(http.MethodPost, o.Key, upload, body, condition)
	return err
}

// WriteOnce puts a file at a key that holds nothing yet, and gives the signed request that reads the key back.
func (s *Service) WriteOnce(bucket, file string, o Object, apply bool) (there bool, read *http.Request, err error) {
	store, err := s.open(bucket)
	if err != nil {
		return false, nil, err
	}
	tag, err := store.etag(o.Key)
	if o.file = file; err == nil && tag == "" && apply {
		err = store.put(o, "")
	}
	if err != nil {
		return false, nil, err
	}
	if read, err = http.NewRequest(http.MethodGet, s.R2+"/"+bucket+"/"+escapePath(o.Key), nil); err == nil {
		sign(read, hash(nil), "auto", store.keys, time.Now())
	}
	return tag != "", read, err
}
