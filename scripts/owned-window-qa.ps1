# QA only. The caller must pass the Process returned by its own Start-Process,
# not a PID lookup. Inspect no other window titles; never choose by title alone.
if (-not ('AuroraQaWindowsV1' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class AuroraQaWindowsV1 {
    delegate bool Each(IntPtr h, IntPtr data);
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left,Top,Right,Bottom; }
    [DllImport("user32.dll",SetLastError=true)] static extern bool EnumWindows(Each f,IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint id);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h,uint what);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h,out Rect r);
    [DllImport("user32.dll",CharSet=CharSet.Unicode,ExactSpelling=true)] static extern int GetWindowTextW(IntPtr h,StringBuilder title,int length);
    [DllImport("user32.dll",SetLastError=true,ExactSpelling=true)] static extern bool PostMessageW(IntPtr h,uint message,IntPtr w,IntPtr l);
    public class Snapshot {
        public int Owned, TitleMatches, Candidates;
        public IntPtr Root;
    }
    static bool Belongs(IntPtr h,int target) {
        uint p; return h!=IntPtr.Zero && GetWindowThreadProcessId(h,out p)!=0 && p==(uint)target;
    }
    static bool ExactTitle(IntPtr h) {
        var title=new StringBuilder(32);
        return GetWindowTextW(h,title,title.Capacity)==9 &&
               String.Equals(title.ToString(),"Aurora AI",StringComparison.Ordinal);
    }
    static bool Ready(IntPtr h) {
        Rect r;
        return GetWindow(h,4)==IntPtr.Zero && IsWindowVisible(h) && !IsIconic(h) &&
               GetClientRect(h,out r) && r.Right>r.Left && r.Bottom>r.Top;
    }
    public static Snapshot Read(int target) {
        var s=new Snapshot();
        if (!EnumWindows(delegate(IntPtr h,IntPtr _) {
            if (!Belongs(h,target)) return true;
            s.Owned++;
            if (!ExactTitle(h)) return true;
            s.TitleMatches++;
            if (Ready(h)) { s.Candidates++; s.Root=h; }
            return true;
        },IntPtr.Zero)) throw new InvalidOperationException("Window enumeration unavailable");
        if(s.Candidates!=1) s.Root=IntPtr.Zero;
        return s;
    }
    public static bool Close(int target,IntPtr selected) {
        if(selected==IntPtr.Zero || Read(target).Root!=selected ||
           !Belongs(selected,target)) return false;
        return PostMessageW(selected,0x10,IntPtr.Zero,IntPtr.Zero);
    }
}
'@
}
function New-AuroraQaIdentity([Diagnostics.Process]$Process,[string]$ExpectedPath) {
    # Hold the original child process handle through teardown; never re-open by PID.
    $null=$Process.Handle
    if($Process.HasExited -or
       ![String]::Equals($Process.MainModule.FileName,[IO.Path]::GetFullPath($ExpectedPath),[StringComparison]::OrdinalIgnoreCase)) {
        throw 'QA child identity unavailable'
    }
    [pscustomobject]@{ Process=$Process; Id=$Process.Id; CreatedTicks=$Process.StartTime.ToUniversalTime().Ticks; Session=$Process.SessionId; Root=[IntPtr]::Zero }
}
function Wait-AuroraQaWindow($Owner,[int]$TimeoutMs=24000) {
    $clock=[Diagnostics.Stopwatch]::StartNew()
    do {
        if($Owner.Process.HasExited){throw "Early exit ($($Owner.Process.ExitCode))"}
        $s=[AuroraQaWindowsV1]::Read($Owner.Id)
        if($s.Root -ne [IntPtr]::Zero){$Owner.Root=$s.Root; return $s.Root}
        Start-Sleep -Milliseconds 100
    } while($clock.ElapsedMilliseconds -lt $TimeoutMs)
    throw "No unique visible Aurora root within ${TimeoutMs}ms: session=$($Owner.Session) ownWindows=$($s.Owned) titleMatches=$($s.TitleMatches) candidates=$($s.Candidates). No renderer diagnosis."
}
function Get-AuroraQaCloseState([bool]$Requested,[bool]$Exited,[int]$Code) {
    if(!$Requested){return 'CLOSE_NOT_SENT'}
    if(!$Exited){return 'GRACEFUL_EXIT_TIMEOUT'}
    if($Code -ne 0){return 'NONZERO_EXIT'}
    return 'GRACEFUL_EXIT'
}
function Stop-AuroraQaWindow($Owner,[int]$TimeoutMs=5000) {
    $p=$Owner.Process
    $state='IDENTITY_UNAVAILABLE'; $clean='NOT_ATTEMPTED'; $code=$null
    if($p.HasExited){$state='EXIT_BEFORE_REQUEST'; $code=$p.ExitCode}
    elseif($p.Id -eq $Owner.Id -and $p.StartTime.ToUniversalTime().Ticks -eq $Owner.CreatedTicks) {
        try {
            $requested=[AuroraQaWindowsV1]::Close($Owner.Id,$Owner.Root)
            $exited=$requested -and $p.WaitForExit($TimeoutMs)
            if($exited){$code=$p.ExitCode}
            $state=Get-AuroraQaCloseState $requested $exited ([int]$code)
        } catch { $state='CLOSE_RECEIPT_UNAVAILABLE' }
        if($state -ne 'GRACEFUL_EXIT' -and !$p.HasExited){
            # Only the process created by this harness, via its retained handle; no tree/name query.
            try { $p.Kill(); $clean=if($p.WaitForExit(3000)){'FORCED_OWNED_EXIT'}else{'CLEANUP_TIMEOUT'} }
            catch { $clean=if($p.HasExited){'EXIT_DURING_CLEANUP'}else{'CLEANUP_UNAVAILABLE'} }
        }
    }
    $receipt=[ordered]@{ state=$state; expectedPid=$Owner.Id; createdUtcTicks=$Owner.CreatedTicks; session=$Owner.Session; exactHwnd=$Owner.Root.ToInt64(); exitCode=$code; failedRunCleanup=$clean; residual=(!$p.HasExited) }
    Write-Host ('Aurora QA close: '+(ConvertTo-Json $receipt -Compress))
    if($state -ne 'GRACEFUL_EXIT' -or $receipt.residual){throw "Desktop close QA: $state; cleanup=$clean"}
}
