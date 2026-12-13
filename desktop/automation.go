//go:build e2e

package main

// A build with the e2e tag lets a test runner drive the running app when
// MYGO_AUTOMATION names a socket. Release builds leave this file out.

import _ "github.com/egoist/mygo/plugins/automation"
