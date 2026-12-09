@echo off
rem orthic#33 linker measurement on Windows: picks the linker from K33_LD (not in cargo's fingerprint) and logs the
rem start and end clock of the final link alone to K33_LOG. Measurement only.
setlocal
set S=%time%
if "%K33_LD%"=="lld" (
  "%K33_RUSTLLD%" -flavor link %*
) else (
  "%K33_LINKEXE%" %*
)
set RC=%ERRORLEVEL%
echo %K33_LD% link rc=%RC% start=%S% end=%time%>> "%K33_LOG%"
exit /b %RC%
