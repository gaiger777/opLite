package csi

import (
	"slices"
	"strings"
	"testing"

	mount "k8s.io/mount-utils"
	"k8s.io/utils/exec"
	testingexec "k8s.io/utils/exec/testing"
)

// scriptedExec answers blkid with blkidOut (exit 2 = no file system) and records every command.
func scriptedExec(blkidOut string, blkidExit int) (*testingexec.FakeExec, *[]string) {
	var ran []string
	fe := &testingexec.FakeExec{}
	action := func(cmd string, args ...string) exec.Cmd {
		ran = append(ran, cmd+" "+strings.Join(args, " "))
		var out testingexec.FakeAction = func() ([]byte, []byte, error) { return nil, nil, nil }
		if cmd == "blkid" {
			out = func() ([]byte, []byte, error) {
				if blkidExit != 0 {
					return nil, nil, &testingexec.FakeExitError{Status: blkidExit}
				}
				return []byte(blkidOut), nil, nil
			}
		}
		return testingexec.InitFakeCmd(&testingexec.FakeCmd{CombinedOutputScript: []testingexec.FakeAction{out}}, cmd, args...)
	}
	for range 4 {
		fe.CommandScript = append(fe.CommandScript, action)
	}
	return fe, &ran
}

// The node's mounter makes a file system only on an empty disk (blkid finds none), with the no-discard
// options, and never over an existing one.
func TestFormatOnlyAnEmptyDisk(t *testing.T) {
	for _, tc := range []struct {
		name, fs, blkid string
		exit            int
		mkfs            string
	}{
		{name: "empty ext4", fs: "ext4", exit: 2, mkfs: "mkfs.ext4 -E nodiscard -F -m0 /dev/sdb"},
		{name: "empty xfs", fs: "xfs", exit: 2, mkfs: "mkfs.xfs -K -f /dev/sdb"},
		{name: "has ext4", fs: "ext4", blkid: "DEVNAME=/dev/sdb\nTYPE=ext4\n"},
		{name: "has xfs, asked ext4", fs: "ext4", blkid: "DEVNAME=/dev/sdb\nTYPE=xfs\n"},
		{name: "partitioned", fs: "ext4", blkid: "DEVNAME=/dev/sdb\nPTTYPE=gpt\n"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			fe, ran := scriptedExec(tc.blkid, tc.exit)
			fm := mount.NewFakeMounter(nil)
			m := newMounter(fm, fe)
			if err := m.FormatAndMount("/dev/sdb", "/staging", tc.fs, nil); err != nil {
				t.Fatal(err)
			}
			mkfs := slices.IndexFunc(*ran, func(c string) bool { return strings.HasPrefix(c, "mkfs.") })
			switch {
			case tc.mkfs == "" && mkfs >= 0:
				t.Fatalf("formatted a disk with a file system: %v", *ran)
			case tc.mkfs != "" && (mkfs < 0 || (*ran)[mkfs] != tc.mkfs):
				t.Fatalf("commands %v, want %q", *ran, tc.mkfs)
			}
			mps, _ := fm.List()
			if len(mps) != 1 || mps[0].Device != "/dev/sdb" || mps[0].Path != "/staging" {
				t.Fatalf("mounts %v", mps)
			}
		})
	}
}
