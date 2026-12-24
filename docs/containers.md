# Загрузка образов через Retriever

[English](en/containers.md) · [Русский](containers.md) · [简体中文](zh-CN/containers.md)

Вместо `mirror.example.com` в примерах нужно подставить домен Retriever с доверенным сертификатом HTTPS. Для доступа к зеркалу используются логин `reader` и отдельный пароль, который не применяется в других сервисах. Примеры рассчитаны на загрузку публичных образов из Docker Hub, Quay, GHCR и registry.k8s.io.

## Вход под своей учётной записью и публикация

В [примере выделенных источников](sources.md) `hub.mirror.example.com` направляет запросы в Docker Hub, а `mirror.example.com:5443` — в частный реестр. Для каждого адреса выполните отдельный вход с учётными данными соответствующего реестра. Домен источника в пути образа указывать не нужно. Для официальных образов Docker Hub указывайте `library/`. Для входа в Docker Hub используйте [токен с правами на нужный репозиторий](https://docs.docker.com/security/access-tokens/). Публикация изменяет внешний реестр. Для примеров нужен подготовленный локальный образ `my-image:1.0`.

```sh
docker login hub.mirror.example.com --username "$DOCKER_USER"
docker pull hub.mirror.example.com/library/alpine:3.22
docker tag my-image:1.0 hub.mirror.example.com/"$DOCKER_USER"/my-image:1.0
docker push hub.mirror.example.com/"$DOCKER_USER"/my-image:1.0

docker login mirror.example.com:5443
docker tag my-image:1.0 mirror.example.com:5443/team/my-image:1.0
docker push mirror.example.com:5443/team/my-image:1.0
```

Так же работает Helm OCI. Выполните `helm registry login mirror.example.com:5443` и используйте `oci://mirror.example.com:5443/team` для `helm push`. Для Kubernetes привяжите `imagePullSecret` к выделенному адресу, включая порт. Параметр `containerd` с `ns` и общие пути ниже относятся к обычному зеркалу.

Поддерживаются Basic и [Bearer](https://docs.docker.com/reference/api/registry/auth/). Для Bearer в режиме `passthrough` реестр должен ответить на неавторизованный запрос `/v2/` кодом 401 с `WWW-Authenticate`. Retriever направляет клиента на локальный `/.retriever/oci/token`. Адрес выдачи токена должен точно совпадать с `tokenUrl` или стандартным значением. Для Docker Hub используется `https://auth.docker.io/token`, для GHCR — `https://ghcr.io/token`, для Quay — `https://quay.io/v2/auth`, для остальных — `/auth` на том же сервере. Настраивайте только доверенный адрес без параметров.

При запросе токена Retriever ожидает один заголовок `WWW-Authenticate` без повторяющихся параметров. Если заголовков несколько или параметр встречается дважды, даже в разном регистре, ответ реестра отклоняется.

Ссылки продолжения загрузки должны вести на тот же реестр. Запись через сторонний сервер хранения не поддерживается. Клиенту можно передавать слои частями. Отмена через DELETE запрещена. После обрыва незавершённая загрузка может остаться на стороне источника. Для проверки конкретного сервера используйте тестовый репозиторий и проверьте публикацию и последующее скачивание по digest.

## Выбор источника

- Когда containerd использует Retriever как зеркало, он добавляет к запросу параметр `ns` с адресом исходного реестра. Тогда `quay.io/argoproj/argocd:v3.1.7` можно оставить в манифесте без изменений.
- При обращении к Retriever как к обычному реестру первый сегмент пути после имени хоста обозначает исходный реестр. Например, `mirror.example.com/quay.io/argoproj/argocd:v3.1.7`.
- Без `ns` и распознанного префикса Retriever обращается к Docker Hub. Чтобы избежать неоднозначности, лучше указать реестр явно, как в `mirror.example.com/docker.io/library/alpine:3.22`.

Путь `/v2/` клиент добавляет к имени хоста автоматически. Вход в реестр проверяет доступ к Retriever. Чтобы проверить скачивание, нужен отдельный pull.

На общем зеркале OCI доступна пагинация списка тегов (`tags/list`). Выделенные источники дополнительно поддерживают список связанных артефактов (`referrers`). Для корректной ссылки `rel="next"` на тот же путь с новым `last` Retriever возвращает заголовок `Link`. Он сохраняет исходный путь клиента, параметр `ns` и, для `referrers`, фильтр `artifactType`.

## Docker Engine

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
docker pull mirror.example.com/ghcr.io/stakater/reloader:v1.4.25
docker pull mirror.example.com/registry.k8s.io/pause:3.10
```

[Штатная настройка Docker Engine `registry-mirrors`](https://docs.docker.com/docker-hub/image-library/mirror/) применяется только к Docker Hub. При явном адресе клиент выбирает учётные данные именно для Retriever. Команда `docker login mirror.example.com` не гарантирует авторизацию при прозрачном перенаправлении запросов к `docker.io`.

## Kubernetes с явным адресом

Если имя образа начинается с адреса Retriever, достаточно обычного [imagePullSecret](https://kubernetes.io/docs/concepts/containers/images/#specifying-imagepullsecrets-on-a-pod) в namespace приложения. В нём должна быть запись для `mirror.example.com`. В этом фрагменте PodSpec используется секрет `retriever-login` типа `kubernetes.io/dockerconfigjson`.

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
```

При явном адресе Retriever настройка зеркала на узлах не требуется. Чтобы сохранить прежние имена образов, нужно настроить среду выполнения контейнеров на всех узлах, где могут запускаться поды, в том числе на серверных.

## k3s

Настройки зеркала нужно объединить с существующими параметрами в `/etc/rancher/k3s/registries.yaml`. Пароль вместо `REPLACE_ME` задаётся непосредственно на узле. Файл с паролем должен иметь права `0600`. Его нельзя добавлять в Git.

```yaml
mirrors:
  docker.io:
    endpoint: ["https://mirror.example.com"]
  quay.io:
    endpoint: ["https://mirror.example.com"]
  ghcr.io:
    endpoint: ["https://mirror.example.com"]
  registry.k8s.io:
    endpoint: ["https://mirror.example.com"]
configs:
  "mirror.example.com":
    auth:
      username: reader
      password: "REPLACE_ME"
```

Изменения вступят в силу при плановом перезапуске `k3s` или `k3s-agent`. Особенности версий описаны в [документации k3s](https://docs.k3s.io/installation/private-registry). По умолчанию после ошибки зеркала k3s может обратиться к исходному реестру. В поддерживаемых версиях флаг `--disable-default-registry-endpoint` отключает это поведение для явно перечисленных реестров.

Проверить загрузку на узле можно следующей командой.

```sh
sudo k3s crictl pull quay.io/argoproj/argocd:v3.1.7
```

## Обычный Kubernetes с containerd

Каталог настроек реестров задаёт параметр `config_path` активного плагина CRI. Если параметр ещё не задан, нужно добавить его в `/etc/containerd/config.toml` по примеру для соответствующей версии. Если секция TOML уже существует, достаточно дополнить её, сохранив остальные настройки.

Для containerd 2.x с конфигурацией версии 3 подходит следующий фрагмент.

```toml
[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/containerd/certs.d"
```

Для containerd 1.x с конфигурацией версии 2 используется другая секция.

```toml
[plugins."io.containerd.grpc.v1.cri".registry]
  config_path = "/etc/containerd/certs.d"
```

После изменения основного файла конфигурации потребуется перезапуск containerd. Изменения в `hosts.toml` применяются без перезапуска. Документация описывает [настройку реестров containerd](https://github.com/containerd/containerd/blob/main/docs/hosts.md).

## k0s со встроенным containerd

В k0s 1.36 и новее со стандартной управляемой конфигурацией путь к каталогу реестров можно указать в файле `/etc/k0s/containerd.d/cri-registry.toml`.

```toml
version = 3

[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/k0s/containerd.d/certs.d"
```

Если каталог уже настроен, можно использовать его. Для более ранних версий формат конфигурации стоит сверить с [документацией k0s](https://docs.k0sproject.io/stable/runtime/#configuring-oci-registry-mirrors). При использовании внешнего CRI действуют правила выбранной среды выполнения.

## Содержимое hosts.toml для containerd и k0s

В каталоге `config_path` для каждого источника нужен свой файл вида `quay.io/hosts.toml`. Для Docker Hub имя каталога — `docker.io`, а адрес исходного реестра в `server` — `https://registry-1.docker.io`. В примере для Quay разрешено обращение к исходному реестру при ошибке зеркала.

```toml
server = "https://quay.io"

[host."https://mirror.example.com"]
  capabilities = ["pull", "resolve"]

  [host."https://mirror.example.com".header]
    Authorization = "Basic REPLACE_WITH_BASE64"
```

Значение `REPLACE_WITH_BASE64` нужно заменить результатом кодирования строки `reader:пароль` в Base64. В конце исходной строки не должно быть перевода строки. Заголовок должен быть привязан только к секции хоста Retriever. Base64 легко декодируется, поэтому для файла нужны права `0600`. Если авторизация на зеркале явно отключена, вложенную секцию `header` нужно удалить целиком.

При `resolve` узел доверяет зеркалу выбор digest по тегу. Для предсказуемого развёртывания лучше закрепить digest. Если прямой доступ к исходному реестру запрещён, одного порядка попыток недостаточно. В таком случае для каждого реестра нужно задать Retriever как единственный `server` и указать его параметры на верхнем уровне согласно документации containerd. Другой вариант — явно указать хост Retriever в PodSpec.

## Podman и CRI-O

В Podman можно явно указать адрес зеркала в имени образа.

```sh
podman login --username reader mirror.example.com
podman pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

Для прозрачного зеркала [containers/image](https://github.com/containers/image/blob/main/docs/containers-registries.conf.5.md) использует `registries.conf`. Источники можно добавить в существующую конфигурацию или вынести в отдельный файл `/etc/containers/registries.conf.d/50-retriever.conf`, если другие файлы не определяют те же префиксы. Адрес исходного реестра входит в путь на зеркале.

```toml
[[registry]]
location = "quay.io"

[[registry.mirror]]
location = "mirror.example.com/quay.io"

[[registry]]
location = "docker.io"

[[registry.mirror]]
location = "mirror.example.com/docker.io"
```

По той же схеме добавляются `ghcr.io` и `registry.k8s.io`. Исходный реестр остаётся резервным источником. Чтобы исключить прямое обращение к нему, секцию с зеркалом нужно заменить прямым переназначением.

```toml
[[registry]]
prefix = "quay.io"
location = "mirror.example.com/quay.io"
```

[Podman](https://docs.podman.io/en/latest/markdown/podman-login.1.html) использует учётные данные пользователя, который запускает pull. Для постоянного хранения можно явно задать `--authfile` при входе и загрузке. CRI-O работает отдельно. Для прозрачной авторизации на узле нужна запись для `mirror.example.com` в файле, путь к которому задаёт параметр [`global_auth_file`](https://github.com/cri-o/cri-o/blob/main/docs/crio.conf.5.md) секции `[crio.image]`. Если учётные данные ещё не настроены, на машине с Podman можно подготовить отдельный файл.

```sh
sudo podman login --authfile /etc/crio/retriever-auth.json --username reader mirror.example.com
sudo chmod 600 /etc/crio/retriever-auth.json
```

```toml
[crio.image]
global_auth_file = "/etc/crio/retriever-auth.json"
```

## Проверка маршрута

В Kubernetes для проверки загрузки на узле с настроенным CRI используется `crictl pull`. Для `ctr` нужно отдельно передать `--hosts-dir`. Если разрешён резервный источник, успешная загрузка сама по себе не подтверждает, что запрос прошёл через зеркало. Для проверки маршрута нужно сопоставить обращения к Retriever с журналом среды выполнения контейнеров.
