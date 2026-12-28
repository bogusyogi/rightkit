package pack

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

// What signtool prints on the Dell for a program of ours, and for one that Microsoft signed.
const (
	ourSignature = `Verifying: viewright.exe


Signature Index: 0 (Primary Signature)
Hash of file (sha256): D97C1B6DC6DF2C2D0B948B6E21DF46EE76DCCE1ED42A49734A3B42F3086552A6

Signing Certificate Chain:
    Issued to: Microsoft Identity Verification Root Certificate Authority 2020

    Issued by: Microsoft Identity Verification Root Certificate Authority 2020

    Expires:   Mon Apr 17 00:14:40 2045

    SHA1 hash: F40042E2E5F7E8EF8189FED15519AECE42C3BFA2


        Issued to: Microsoft ID Verified Code Signing PCA 2021

        Issued by: Microsoft Identity Verification Root Certificate Authority 2020

        Expires:   Wed Apr 02 01:45:20 2036

        SHA1 hash: 8E750F459DAF9A79D6370DB747AD2226866AD818


            Issued to: Microsoft ID Verified CS EOC CA 03

            Issued by: Microsoft ID Verified Code Signing PCA 2021

            Expires:   Wed Mar 26 23:41:28 2031

            SHA1 hash: C1E16A2011AA98EAA598F759A13BDA2E742D8881


                Issued to: Damned Ventures LLC

                Issued by: Microsoft ID Verified CS EOC CA 03

                Expires:   Tue Dec 29 05:26:26 2026

                SHA1 hash: 9A5CA8BFA004B0584721AB770C17BE27AD7FB5EC


The signature is timestamped: Sun Dec 27 20:16:58 2026

Timestamp Verified by:
    Issued to: Microsoft Identity Verification Root Certificate Authority 2020

    Issued by: Microsoft Identity Verification Root Certificate Authority 2020

    Expires:   Mon Apr 17 00:14:40 2045

    SHA1 hash: F40042E2E5F7E8EF8189FED15519AECE42C3BFA2


        Issued to: Microsoft Public RSA Timestamping CA 2020

        Issued by: Microsoft Identity Verification Root Certificate Authority 2020

        Expires:   Tue Nov 20 02:12:31 2035

        SHA1 hash: 27F0ABAC2877BA255F62B389B43FF539A0FB598E


            Issued to: Microsoft Public RSA Time Stamping Authority

            Issued by: Microsoft Public RSA Timestamping CA 2020

            Expires:   Fri Dec 03 01:34:18 2027

            SHA1 hash: B603A99FC62FE65304F10D74BF80314013D4E2E8



Successfully verified: D:\claude\viewright\src-tauri\target\x86_64-pc-windows-msvc\release\viewright.exe


Number of files successfully Verified: 1

Number of warnings: 0

Number of errors: 0`
	otherSignature = `Verifying: onnxruntime.dll


Signature Index: 0 (Primary Signature)
Hash of file (sha256): A1E9B9553D9F251B3369E29CFD0C5153C07B7DE760A2856822731F8C24EB8F90

Signing Certificate Chain:
    Issued to: Microsoft Root Certificate Authority 2011

    Issued by: Microsoft Root Certificate Authority 2011

    Expires:   Sun Mar 23 03:43:04 2036

    SHA1 hash: 8F43288AD272F3103B6FB1428485EA3014C0BCFE


        Issued to: Microsoft Code Signing PCA 2011

        Issued by: Microsoft Root Certificate Authority 2011

        Expires:   Thu Jul 09 02:39:09 2026

        SHA1 hash: F252E794FE438E35ACE6E53762C0A234A2C52135


            Issued to: Microsoft Corporation

            Issued by: Microsoft Code Signing PCA 2011

            Expires:   Wed Jun 17 23:51:37 2026

            SHA1 hash: 3F56A45111684D454E231CFDC4DA5C8D370F9816


The signature is timestamped: Tue Mar 17 06:00:13 2026

Timestamp Verified by:
    Issued to: Microsoft Root Certificate Authority 2010

    Issued by: Microsoft Root Certificate Authority 2010

    Expires:   Sun Jun 24 03:34:01 2035

    SHA1 hash: 3B1EFD3A66EA28B16697394703A72CA340A05BD5


        Issued to: Microsoft Time-Stamp PCA 2010

        Issued by: Microsoft Root Certificate Authority 2010

        Expires:   Tue Oct 01 00:02:25 2030

        SHA1 hash: 36056A5662DCADECF82CC14C8B80EC5E0BCC59A6


            Issued to: Microsoft Time-Stamp Service

            Issued by: Microsoft Time-Stamp PCA 2010

            Expires:   Tue May 18 01:10:04 2027

            SHA1 hash: 231F3AAD84FC0ED060DC903300EB1E7894888C2A



Successfully verified: D:\claude\heardright\tauri-app-next\src-tauri\resources\runtime\onnxruntime.dll


Number of files successfully Verified: 1

Number of warnings: 0

Number of errors: 0`
)

func TestOnlyOurTimestampedSignatureCounts(t *testing.T) {
	if err := checkVerification(ourSignature, "viewright.exe"); err != nil {
		t.Error(err)
	}
	if checkVerification(otherSignature, "onnxruntime.dll") == nil {
		t.Error("a program signed by someone else was accepted")
	}
	before, _, _ := strings.Cut(ourSignature, "The signature is timestamped")
	if checkVerification(before, "viewright.exe") == nil {
		t.Error("a signature without a timestamp was accepted")
	}
}

func TestReadsTheVersionFromTheProgram(t *testing.T) {
	name, end := string(wide("ProductVersion")), "\x00\x00"
	program := "MZ" + name + string(wide(" is asked for here")) + end + name + end + end + string(wide("1.2.3-beta.1")) + end + "rest"
	if got := productVersion([]byte(program)); got != "1.2.3-beta.1" {
		t.Errorf("read %q", got)
	}
	if got := productVersion([]byte("MZ" + name)); got != "" {
		t.Errorf("read %q from a program without a version", got)
	}
}

// An installer whose uninstaller was not signed has reached customers.
func TestInstallerAndUninstallerAreBothSigned(t *testing.T) {
	dir := t.TempDir()
	list := filepath.Join(dir, "signed.txt")
	t.Setenv(signedList, list)
	if checkSignedList(list) == nil {
		t.Error("nothing was signed, and it was accepted")
	}
	program, installer := write(t, filepath.Join(dir, "app.exe"), "MZ"), write(t, filepath.Join(dir, "setup.exe"), "MZ NullsoftInst")
	for _, path := range []string{program, installer} {
		if err := noteSigned(path); err != nil {
			t.Fatal(err)
		}
	}
	if checkSignedList(list) == nil {
		t.Error("an unsigned uninstaller was accepted")
	}
	if err := noteSigned(installer); err != nil {
		t.Fatal(err)
	}
	if err := checkSignedList(list); err != nil {
		t.Error(err)
	}
}

func TestWindowsSettings(t *testing.T) {
	dir := t.TempDir()
	write(t, filepath.Join(dir, "app", "src-tauri", "tauri.conf.json"), "{}")
	write(t, filepath.Join(dir, "flat", "tauri.conf.json"), "{}")
	write(t, filepath.Join(dir, "neither", "package.json"), "{}")
	read := func(windows string) error {
		_, err := ReadConfig(write(t, filepath.Join(dir, "right-package.json"), `{"app":"sample","provider":"r2-rightapps","windows":`+windows+`}`))
		return err
	}
	for _, project := range []string{"app", "flat"} {
		if err := read(`{"installer":"Sample_x64-setup.exe","project":"` + project + `"}`); err != nil {
			t.Error(err)
		}
	}
	for _, bad := range []string{`{"installer":"Sample.exe","project":"app"}`, `{"installer":"Sample_x64-setup.exe","project":"gone"}`, `{"installer":"Sample_x64-setup.exe","project":"neither"}`, `null`} {
		if read(bad) == nil {
			t.Errorf("%s was accepted", bad)
		}
	}
	if _, err := os.Stat(filepath.Join(dir, "app")); err != nil {
		t.Error(err)
	}
}

// Every file the installer includes from its own folder must be there, or an app only finds out while it is being packaged.
func TestTheInstallerTemplatesAreComplete(t *testing.T) {
	folder := filepath.Join(t.TempDir(), "installer")
	if err := WriteTemplates(folder); err != nil {
		t.Fatal(err)
	}
	files, err := os.ReadDir(folder)
	if err != nil {
		t.Fatal(err)
	}
	needed := regexp.MustCompile(`(?:__FILEDIR__|RK_TEMPLATES)\}\\([A-Za-z0-9.-]+)`)
	found := 0
	for _, file := range files {
		text, err := os.ReadFile(filepath.Join(folder, file.Name()))
		if err != nil {
			t.Fatal(err)
		}
		for _, include := range needed.FindAllStringSubmatch(string(text), -1) {
			found++
			if _, err := os.Stat(filepath.Join(folder, include[1])); err != nil {
				t.Errorf("%s includes %s, which is not there", file.Name(), include[1])
			}
		}
	}
	if found == 0 {
		t.Error("no include was found")
	}
	main, err := os.ReadFile(filepath.Join(folder, "nsis-in-place-upgrade.nsi"))
	if err != nil || !strings.Contains(string(main), "!uninstfinalize") {
		t.Error("the main template does not sign the uninstaller:", err)
	}
}
