# Only the explicit -InteractiveFixtures QA starts this disposable process.
param([Parameter(Mandatory=$true)][ValidateSet('Accept','Ignore')][string]$Mode)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
$form=New-Object Windows.Forms.Form
$form.Text='Aurora AI'
$decoy=New-Object Windows.Forms.Form
$decoy.Text='Aurora AI test helper'
$form.Add_Shown({$decoy.Show()})
if($Mode -eq 'Ignore'){$form.Add_FormClosing({param($sender,$eventArgs) $eventArgs.Cancel=$true})}
$expiry=New-Object Windows.Forms.Timer
$expiry.Interval=18000
$expiry.Add_Tick({[Environment]::Exit(91)})
$expiry.Start()
try { [Windows.Forms.Application]::Run($form) }
finally { $expiry.Dispose(); $decoy.Dispose(); $form.Dispose() }
