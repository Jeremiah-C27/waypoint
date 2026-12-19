$ErrorActionPreference = 'Stop'
try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $verifier = [Windows.Security.Credentials.UI.UserConsentVerifier, Windows.Security.Credentials.UI, ContentType=WindowsRuntime]
    $resultType = [Windows.Security.Credentials.UI.UserConsentVerificationResult, Windows.Security.Credentials.UI, ContentType=WindowsRuntime]
    $window = [System.Diagnostics.Process]::GetProcessById(WAYPOINT_PROCESS_ID).MainWindowHandle
    if ($window -eq [IntPtr]::Zero) { exit 1 }

    # Desktop apps must supply the owner HWND through IUserConsentVerifierInterop.
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("39e050c3-4e74-441a-8dc0-b81104df949c"), InterfaceType(ComInterfaceType.InterfaceIsIInspectable)]
interface IUserConsentVerifierInterop {
    [return: MarshalAs(UnmanagedType.IInspectable)]
    object RequestVerificationForWindowAsync(IntPtr window, [MarshalAs(UnmanagedType.HString)] string message, ref Guid iid);
}
public static class WaypointConsent {
    public static object Request(object factory, IntPtr window) {
        // IAsyncOperation<UserConsentVerificationResult>
        var iid = new Guid("fd596ffd-2318-558f-9dbe-d21df43764a5");
        return ((IUserConsentVerifierInterop)factory).RequestVerificationForWindowAsync(
            window, "Unlock Waypoint or change its lock settings", ref iid);
    }
}
'@
    $factory = [System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeMarshal]::GetActivationFactory($verifier)
    $operation = [WaypointConsent]::Request($factory, $window)
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    } | Select-Object -First 1
    $task = $asTask.MakeGenericMethod($resultType).Invoke($null, @($operation))
    $result = $task.GetAwaiter().GetResult()
    if ($null -ne $result -and $result.GetType() -eq $resultType -and $result.ToString() -ceq 'Verified') {
        exit 42
    }
    exit 43
} catch {
    exit 1
}
