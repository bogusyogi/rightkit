package owner

import "strings"

// ImageIsRunning is snapshot::image_is_running: whether any process runs the image image (compared
// without case). An error when the processes cannot be listed.
func ImageIsRunning(image string) (bool, error) {
	all, err := listProcessNames()
	if err != nil {
		return false, err
	}
	for _, name := range all {
		if strings.EqualFold(name, image) {
			return true, nil
		}
	}
	return false, nil
}
