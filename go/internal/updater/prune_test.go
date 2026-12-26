package updater

import (
	"os"
	"slices"
	"testing"
)

// After any number of updates only the running version and the one before it
// stay on disk, for the command and for the updater installed beside it.
func TestOnlyTheCurrentAndPreviousVersionStayOnDisk(t *testing.T) {
	in := newInstall(t, "1.0.0")
	l := layoutFromHome(in.home)
	// A forced reinstall leaves a second name of the file it replaced.
	in.run("1.0.0", release{version: "1.0.0"}, "--force")
	current := "1.0.0"
	for _, next := range []string{"1.1.0", "1.2.0", "1.3.0"} {
		in.run(current, release{version: next})
		if got := in.installed("update"); got != next {
			t.Fatalf("installed %s, want %s", got, next)
		}
		current = next
	}
	entries, err := os.ReadDir(l.dir)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, entry := range entries {
		names = append(names, entry.Name())
	}
	want := []string{
		".update.lock",
		"promptscope-1.2.0", "promptscope-1.3.0",
		"promptscope-update-1.2.0", "promptscope-update-1.3.0",
	}
	slices.Sort(names)
	if !slices.Equal(names, want) {
		t.Fatalf("left in %s:\n%q\nwant\n%q", l.dir, names, want)
	}
}
