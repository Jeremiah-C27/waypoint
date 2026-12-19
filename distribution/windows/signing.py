"""Windows signing uses the current user's certificate store. Never export a private key."""
import os
import subprocess


def verify(path, cert):
    subprocess.run(["signtool", "verify", "/pa", "/v", "/tw", path], check=True)
    # SignTool verifies trust but any trusted publisher could pass that check.
    subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                    "$ErrorActionPreference = 'Stop'; "
                    "$s = Get-AuthenticodeSignature -LiteralPath $env:WAYPOINT_VERIFY_PATH; "
                    "if ($s.Status -ne 'Valid' -or !$s.TimeStamperCertificate -or "
                    "$s.SignerCertificate.Thumbprint -ne $env:WAYPOINT_VERIFY_CERT) { exit 1 }"],
                   env={**os.environ, "WAYPOINT_VERIFY_PATH": str(path.resolve()),
                        "WAYPOINT_VERIFY_CERT": cert}, check=True)


def sign(path, cert):
    subprocess.run(["signtool", "sign", "/sha1", cert, "/fd", "SHA256",
                    "/tr", "http://timestamp.digicert.com", "/td", "SHA256", path], check=True)
    verify(path, cert)
