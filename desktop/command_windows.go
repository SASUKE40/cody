package main

import (
	"os/exec"
	"syscall"
	"unsafe"
)

func command(exe string, args ...string) *exec.Cmd {
	cmd := exec.Command(exe, args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: 0x08000000}
	return cmd
}

// A GUI process has no usable standard handles. Give sign-in its own console.
func signInTerminal(exe, name string) error {
	app, err := syscall.UTF16PtrFromString(exe)
	if err != nil {
		return err
	}
	args, err := syscall.UTF16PtrFromString(syscall.EscapeArg(exe) + " --login " + syscall.EscapeArg(name))
	if err != nil {
		return err
	}
	var info syscall.ProcessInformation
	var start syscall.StartupInfo
	start.Cb = uint32(unsafe.Sizeof(start))
	const createNewConsole = 0x10
	if err := syscall.CreateProcess(app, args, nil, nil, false, createNewConsole, nil, nil, &start, &info); err != nil {
		return err
	}
	syscall.CloseHandle(info.Thread)
	return syscall.CloseHandle(info.Process)
}
