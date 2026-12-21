# Code signing policy / Kod imzalama politikası

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

Windows releases of Frost Browser are built from this repository by GitHub Actions
(`.github/workflows/release.yml`) and signed only after a manual approval. Only binaries built from
this project's own source code are signed.

## Team roles

| Role | Members |
| --- | --- |
| Committers and reviewers | [bigboycagan](https://github.com/bigboycagan) |
| Approvers | [bigboycagan](https://github.com/bigboycagan) |

All team members use multi-factor authentication on GitHub and SignPath.

## Privacy

Frost Browser does not send any information to the project or to any other networked system unless the user
asks for it, for example by opening a website or typing a search. There is no telemetry, analytics or crash
reporting. Bookmarks, history and settings stay in a local database on the user's computer.

Third-party components that affect users:

- Web pages are displayed by Microsoft Edge WebView2. See the [Microsoft Privacy Statement](https://www.microsoft.com/privacy/privacystatement).
- Searches go to the search engine the user picks in settings (Google, Bing, DuckDuckGo, Yandex or Brave), under that engine's own privacy policy.

---

**Türkçe.** Ücretsiz kod imzalama [SignPath.io](https://about.signpath.io) tarafından, sertifika [SignPath Foundation](https://signpath.org) tarafından sağlanır.
Windows sürümleri bu depodan GitHub Actions ile derlenir ve elle onaylandıktan sonra imzalanır.
Frost, sen bir site açmadıkça ya da arama yapmadıkça hiçbir yere veri göndermez. Telemetri yoktur, verilerin bilgisayarında kalır.
