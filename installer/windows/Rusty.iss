#define Payload "..\..\target\setup\payload"
[Setup]
AppId=RustyVCS
AppName=Rusty
AppVersion={#Version}
DefaultDirName={localappdata}\Programs\Rusty
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
DisableWelcomePage=no
DisableDirPage=no
OutputDir=..\..\target\setup\out
OutputBaseFilename=Rusty-Setup-{#Version}-x64
ChangesEnvironment=yes
UninstallDisplayName=Rusty
#ifdef Signed
SignTool=rustysign
SignedUninstaller=yes
#endif

[Files]
Source: "{#Payload}\*.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "{#Payload}\LICENSE*"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: path; Description: "Add Rusty to my PATH"

[Code]
var
  Terms: TWizardPage;
  Consent: TNewCheckBox;

procedure ConsentChanged(Sender: TObject);
begin
  WizardForm.NextButton.Enabled := Consent.Checked;
end;

procedure CurPageChanged(Page: Integer);
begin
  WizardForm.NextButton.Enabled := (Page <> Terms.ID) or Consent.Checked;
end;

procedure InitializeWizard;
var
  Memo: TNewMemo;
begin
  Terms := CreateCustomPage(wpWelcome, 'License agreement', 'Review the terms before continuing.');
  Memo := TNewMemo.Create(Terms);
  Memo.Parent := Terms.Surface;
  Memo.Width := Terms.SurfaceWidth;
  Memo.Height := Terms.SurfaceHeight - ScaleY(42);
  Memo.ReadOnly := True;
  Memo.ScrollBars := ssVertical;
  ExtractTemporaryFile('LICENSE');
  Memo.Lines.LoadFromFile(ExpandConstant('{tmp}\LICENSE'));
  Consent := TNewCheckBox.Create(Terms);
  Consent.Parent := Terms.Surface;
  Consent.Top := Memo.Height + ScaleY(8);
  Consent.Width := Terms.SurfaceWidth;
  Consent.Caption := 'I accept the terms and have written permission to use Rusty.';
  Consent.OnClick := @ConsentChanged;
end;

function NextButtonClick(Page: Integer): Boolean;
begin
  Result := (Page <> Terms.ID) or Consent.Checked;
  if not Result then MsgBox('Accept the license to continue.', mbInformation, MB_OK);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Dir: String;
begin
  Dir := ExpandConstant('{app}\bin\');
  if not Consent.Checked then Result := 'License acceptance required.'
  else if (FileExists(Dir+'rusty.exe') or FileExists(Dir+'rty.exe') or FileExists(Dir+'kg.exe'))
    and not FileExists(ExpandConstant('{app}\unins000.exe')) then
    Result := 'Existing binaries found. Choose an empty destination.';
end;

procedure VerifyTool(FileName, Args: String);
var
  Code: Integer;
begin
  if not Exec(ExpandConstant('{app}\bin\') + FileName, Args, ExpandConstant('{app}\bin'),
    SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    RaiseException('Verification failed for ' + FileName);
end;

procedure CurStepChanged(Step: TSetupStep);
var
  Paths, Dir: String;
begin
  if Step <> ssPostInstall then exit;
  Dir := ExpandConstant('{app}\bin');
  VerifyTool('rusty.exe', '--version');
  VerifyTool('rty.exe', '--version');
  VerifyTool('kg.exe', '--help');
  VerifyTool('rusty.exe', 'graph --help');
  if WizardIsTaskSelected('path') then begin
    RegQueryStringValue(HKCU, 'Environment', 'Path', Paths);
    if Pos(';' + Lowercase(Dir) + ';', ';' + Lowercase(Paths) + ';') = 0 then begin
      if Paths <> '' then Paths := Paths + ';';
      if not RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Paths + Dir) then
        RaiseException('Could not update PATH.');
      RegWriteStringValue(HKCU, 'Software\RustySetup', 'AddedPath', Dir);
    end;
  end;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Paths, Dir: String;
  Index: Integer;
begin
  if (Step = usPostUninstall) and RegQueryStringValue(HKCU, 'Software\RustySetup', 'AddedPath', Dir)
    and (Dir = ExpandConstant('{app}\bin')) and RegQueryStringValue(HKCU, 'Environment', 'Path', Paths) then begin
    Paths := ';' + Paths + ';';
    Index := Pos(';' + Dir + ';', Paths);
    if Index > 0 then begin
      Delete(Paths, Index, Length(Dir)+1);
      if Length(Paths) <= 2 then RegDeleteValue(HKCU, 'Environment', 'Path')
      else RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Copy(Paths, 2, Length(Paths)-2));
    end;
    RegDeleteValue(HKCU, 'Software\RustySetup', 'AddedPath');
  end;
end;
