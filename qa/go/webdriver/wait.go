package webdriver

import "time"

const PollInterval = 250 * time.Millisecond

func Until(timeout time.Duration, interval time.Duration, condition func() (bool, error)) (bool, error) {
	deadline := time.Now().Add(timeout)
	for {
		done, err := condition()
		if err != nil {
			return false, err
		}
		if done {
			return true, nil
		}
		if !time.Now().Before(deadline) {
			return false, nil
		}
		time.Sleep(interval)
	}
}
