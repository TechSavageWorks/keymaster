# Code signing

`Keymaster.exe` is signed with Azure Artifact Signing, the same setup as the owner's other apps.

| Setting | Value |
| --- | --- |
| Endpoint | `https://eus.codesigning.azure.net` |
| Signing account | `networktoolkit-signing` |
| Certificate profile | `jpaull-codesign` |
| Sign tool | `sign` 0.9.1-beta.25278.1 (dotnet global tool) |

- The GitHub environment `release` holds the secrets `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` and `AZURE_SUBSCRIPTION_ID`.
- The Entra app registration **github-codesign** has a federated credential for this repository's `release` environment, so no password is stored. Don't create new app registrations, client secrets or certificates.
- `.github/workflows/release.yml` signs, refuses anything `Get-AuthenticodeSignature` doesn't call `Valid`, and writes `SHA256SUMS`.

Before installing an update, the app checks that it comes from this repository's releases, matches GitHub's SHA-256 digest, is a Windows program, and has a signature Windows trusts.
