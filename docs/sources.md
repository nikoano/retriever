# Зеркала пакетов и файлов

[Русский](sources.md) · [English](en/sources.md)

В настройках клиентов вместо `mirror.example.com` нужно указать домен зеркала. В примере HTTPS-запросы принимает внешний reverse proxy на той же машине. Он должен передавать `Authorization` и исходный путь, включая экранированные символы. Для ссылок на архивы Retriever использует внешний адрес из `publicUrl`. Адрес указывается без пути и завершающего слеша.

```yaml
mirror:
  listen: 127.0.0.1:8081
  publicUrl: https://mirror.example.com
  auth:
    password: ${MIRROR_PASSWORD}
  sources:
    helm:
      argo: https://argoproj.github.io/argo-helm/
    fixed:
      node: https://nodejs.org/dist/
upstreams:
  - type: direct
```

Retriever поддерживает три способа адресации.

- **Явный путь** работает с общим логином `reader`. Например, `/maven/org/…`.
- **Специальный логин** выбирает источник при запросах от корня. Например, клиент с логином `maven` может обращаться к `/org/…`. У всех логинов один пароль. При конфликте логина и явного пути запрос отклоняется.
- **Распознавание по запросу** доступно для файлов GitHub Releases, ряда Maven-артефактов, Go Modules и NuGet. Если настроен единственный репозиторий Helm, его индекс доступен по `/index.yaml`. Явные пути предпочтительны для клиентов, которые запрашивают файлы разных типов или хранят только один набор учётных данных на домен.

Для закрытой сети можно указать `mirror.auth.enabled: false`. Тогда для npm и PyPI обязательны явные префиксы. При работе через HTTPS с авторизацией для пароля подходит хранилище учётных данных клиента или файл, доступный только владельцу. Пароль нельзя включать в исходный код или URL.

## Адреса

| Путь от корня | Специальный логин | Что доступно |
|---|---|---|
| `/maven/` | `maven` | Maven Central |
| `/gradle/` | `gradle` | Gradle Plugin Portal, формат Maven |
| `/gradle-distributions/` | `gradle-distributions` | Архивы и контрольные суммы Gradle Wrapper |
| `/npm/` | `npm` | Метаданные публичного npm и tarball |
| `/pypi/simple/` | `pypi` | PyPI Simple API в HTML и JSON, файлы с files.pythonhosted.org |
| `/helm/argo/` | `helm-argo` | HTTP-репозиторий Helm из примера |
| `/cargo/` | `cargo` | Разреженный индекс crates.io и архивы |
| `/go/` | `go` | proxy.golang.org |
| `/nuget/v3/index.json` | `nuget` | Индекс NuGet v3, метаданные и nupkg |
| `/gems/` | `gems` | RubyGems |
| `/composer/` | `composer` | Метаданные Composer 2 на Packagist, zipball с GitHub |
| `/debian/`, `/debian-security/` | `debian`, `debian-security` | Debian и обновления безопасности |
| `/ubuntu/`, `/ubuntu-security/`, `/ubuntu-ports/` | `ubuntu`, `ubuntu-security`, `ubuntu-ports` | Ubuntu, обновления безопасности и порты |
| `/alpine/` | `alpine` | Alpine APK |
| `/rpm/` | `rpm` | Fedora, каталог `/pub/fedora/linux/` |
| `/github/` | `github` | Файлы GitHub Releases |
| `/fixed/node/` | `fixed-node` | Файлы Node.js из примера |

### GitHub Releases и фиксированные источники

Для файлов релизов можно заменить только домен GitHub. В примерах `curl` запросит пароль интерактивно.

```sh
curl -fu reader -O https://mirror.example.com/argoproj/argo-helm/releases/download/argo-cd-8.5.7/argo-cd-8.5.7.tgz
curl -fu reader -O https://mirror.example.com/fixed/node/v22.0.0/SHASUMS256.txt
```

Поддерживаются пути `/<owner>/<repo>/releases/download/<tag>/<file>` и `/<owner>/<repo>/releases/latest/download/<file>`. Ссылка должна вести на отдельный файл релиза. Ссылки на ветки и файлы из дерева Git не поддерживаются.

Для других сайтов со статическими файлами адрес каталога HTTPS задаётся в `mirror.sources.fixed.<имя>`. Retriever добавляет к нему оставшуюся часть пути. Клиент не может сменить адрес назначения, передать строку запроса или перейти по редиректу за пределы каталога. Содержимое файлов не изменяется. Каталог доступен всем пользователям зеркала, поэтому в нём не должно быть закрытых данных.

## Настройка клиентов

### Maven и Gradle

В `~/.m2/settings.xml` нужно добавить записи в существующие секции `mirrors` и `servers`. Идентификаторы зеркала и сервера должны совпадать.

```xml
<settings>
  <mirrors>
    <mirror>
      <id>retriever</id>
      <mirrorOf>central</mirrorOf>
      <url>https://mirror.example.com/maven/</url>
    </mirror>
  </mirrors>
  <servers>
    <server>
      <id>retriever</id>
      <username>reader</username>
      <password>${env.MIRROR_PASSWORD}</password>
    </server>
  </servers>
</settings>
```

В Gradle репозитории плагинов и зависимостей задаются в `settings.gradle.kts`.

```kotlin
pluginManagement {
    repositories {
        maven("https://mirror.example.com/gradle/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
dependencyResolutionManagement {
    repositories {
        maven("https://mirror.example.com/maven/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
```

Для Gradle Wrapper при изменении адреса в `gradle-wrapper.properties` важно сохранить имя архива используемой версии и проверенную контрольную сумму `distributionSha256Sum`. Пример адреса — `distributionUrl=https\://mirror.example.com/gradle-distributions/gradle-8.14.2-bin.zip`. Авторизация Wrapper настраивается [отдельно](https://docs.gradle.org/current/userguide/gradle_wrapper.html#sec:authenticated_download).

### npm и pip

В пользовательском `.npmrc` токен привязывается к пути реестра.

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

Зеркало принимает запросы на чтение. Публикация, `npm login` и отправка отчёта `npm audit` через него не поддерживаются. Если в lock-файле указаны URL других хостов, клиент может загрузить зависимости напрямую.

Для pip учётные данные хранятся в `~/.netrc` с правами `0600`. Пример записи — `machine mirror.example.com login reader password <пароль>`. В Windows файл называется `_netrc`. Следующая команда скачивает пакет без зависимостей.

```sh
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

### Helm

```sh
printf '%s' "$MIRROR_PASSWORD" | helm repo add retriever-argo https://mirror.example.com/helm/argo/ --username reader --password-stdin
helm pull retriever-argo/argo-cd --version 8.5.7
```

Каждому источнику соответствует собственный индекс. Retriever переписывает ссылки на архивы внутри настроенного каталога и на файлы GitHub Releases. Версии, для которых в индексе нет ни одной такой ссылки, отфильтровываются. Индекс изменяется, поэтому подпись файла `index.yaml` не сохраняется. Архивы передаются без изменений.

### Argo CD

Для HTTP-чарта в `mirror.sources.helm` нужна запись `podinfo: https://stefanprodan.github.io/podinfo/`. В Argo CD нужно создать Secret репозитория и Application. Пароль подставляется через принятый в проекте механизм доставки секретов. Если сертификат зеркала выдан внутренним центром сертификации, доверенный сертификат CA нужно добавить в [argocd-tls-certs-cm](https://argo-cd.readthedocs.io/en/stable/operator-manual/declarative-setup/#repositories-using-self-signed-tls-certificates-or-are-signed-by-custom-ca) по имени хоста.

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: retriever-podinfo
  namespace: argocd
  labels:
    argocd.argoproj.io/secret-type: repository
type: Opaque
stringData:
  type: helm
  name: retriever-podinfo
  url: https://mirror.example.com/helm/podinfo/
  username: reader
  password: REPLACE_ME
---
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: podinfo
  namespace: argocd
spec:
  project: default
  source:
    repoURL: https://mirror.example.com/helm/podinfo/
    chart: podinfo
    targetRevision: 6.7.1
    helm:
      values: |
        replicaCount: 1
  destination:
    server: https://kubernetes.default.svc
    namespace: app
  syncPolicy:
    automated: {}
```

Пример рассчитан на существующий namespace `app` и проект, который разрешает указанные источник и назначение. Для другого кластера в `destination.server` нужно указать его зарегистрированный адрес.

Для того же чарта в **OCI** адрес `mirror.example.com/ghcr.io/stefanprodan/charts` без схемы указывается в обоих полях — `stringData.url` и `spec.source.repoURL`. В `stringData` нужно добавить `enableOCI: "true"` и сохранить `type: helm`. Секция `mirror.sources.helm` для OCI не требуется.

Argo CD загружает через зеркало сам чарт. Образы из полученных манифестов скачивает среда выполнения контейнеров на узлах. Для неё [зеркало настраивается отдельно](containers.md).

### Cargo и Go

Для Cargo нужны следующие секции в `~/.cargo/config.toml`.

```toml
[source.crates-io]
replace-with = "retriever"

[source.retriever]
registry = "sparse+https://mirror.example.com/cargo/"

[registries.retriever]
index = "sparse+https://mirror.example.com/cargo/"
credential-provider = "cargo:token"
```

Токен реестра Cargo передаётся через `CARGO_REGISTRIES_RETRIEVER_TOKEN`. Для Go можно использовать `.netrc` и `GOPROXY=https://mirror.example.com/go/`. При стандартном значении `GOSUMDB` Retriever передаёт запросы проверки контрольных сумм через тот же выход к `sum.golang.org`. Клиент Go самостоятельно проверяет ответы.

### NuGet, RubyGems и Composer

В список источников NuGet нужно добавить `https://mirror.example.com/nuget/v3/index.json`, а в настройках источника указать логин и пароль. HTTPS нужен даже при отключённой авторизации, поскольку NuGet может отклонить HTTP при обращении к метаданным проверки подписей.

В RubyGems источником пакетов служит `https://mirror.example.com/gems/`. Для Composer 2 нужны репозиторий типа `composer` с адресом `https://mirror.example.com/composer/` и учётные данные HTTP Basic для домена зеркала. Для скачивания архивов через зеркало Composer нужен ZIP-модуль PHP или утилита unzip. Иначе клиент может перейти к клонированию из Git.

### Системные репозитории

В настройках клиента меняется только базовый URL. Имя дистрибутива, архитектура, компоненты и параметры доверия к подписям остаются прежними.

- APT для Debian — `https://mirror.example.com/debian/` и `https://mirror.example.com/debian-security/`. Для авторизации в каталоге `/etc/apt/auth.conf.d/` нужен файл с правами `0600` и учётными данными для домена зеркала.
- APK — `https://mirror.example.com/alpine/v3.24/main`. Для клиента без поддержки авторизации подойдёт отдельное зеркало в закрытой сети.
- DNF для Fedora — `baseurl=https://mirror.example.com/rpm/releases/$releasever/Everything/$basearch/os/`. В настройках соответствующего репозитория вместо `metalink` нужно указать этот `baseurl`.

## Ограничения

- Метаданные, которые нужно переписать, обрабатываются в памяти. Предельный размер одного такого документа — 64 МиБ, в том числе после распаковки gzip. Пакеты и архивы передаются потоком.
- Конфигурация зеркала не меняет адреса Git-зависимостей, внешние загрузки из скриптов установки и произвольные URL в lock-файлах.
- В Composer предусмотрены ссылки на GitHub zipball. Другие внешние хосты архивов, сервисы аудита и Git-клоны могут требовать прямого доступа.
- Разрешения исходящего транспорта, учётные данные клиента зеркала и доступ к источнику проверяются независимо. Встроенные источники рассчитаны на публичные пакеты.
