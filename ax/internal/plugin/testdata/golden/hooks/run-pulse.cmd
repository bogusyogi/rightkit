@echo off
rem Run `pulse chat claude-hook` with the hook's stdin. Silent and successful when pulse is absent.
where pulse >nul 2>nul
if errorlevel 1 exit /b 0
pulse chat claude-hook
exit /b %ERRORLEVEL%
