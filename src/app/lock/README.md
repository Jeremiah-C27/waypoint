# Waypoint app lock

Enable the lock in Settings and verify the OS prompt. The lock covers the Waypoint window on startup and after inactivity. It leaves background tunnels and monitoring active. The tray offers only Open and Quit while enabled. Lock the OS session to protect other programs or prevent access by anyone who can edit your user files. Waypoint stores only the timeout in its user configuration folder.

Windows 11 requires Windows Hello and Windows PowerShell 5.1. Linux requires polkit, pkcheck, and an active desktop authentication agent. Debian and RPM builds include the policy. For a portable Linux install, run this from the folder containing the policy before enabling the lock.

```sh
sudo install -o root -g root -m 0644 com.astra.waypoint.unlock.policy /usr/share/polkit-1/actions/com.astra.waypoint.unlock.policy
```

Disable the lock in Settings before uninstalling the policy or changing OS verification methods. If verification becomes unavailable, restore the original OS sign-in method or reinstall the shipped Linux policy. No Waypoint password or recovery PIN is created.
