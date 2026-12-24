"""Pin official Chinese Kubernetes operational documents for local retrieval evals.

No commands contained in source documents are executed. Preserve original event
time as unknown and keep simulation timestamps separate in the replay manifest.
"""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import hashlib
import json
import urllib.request
import truststore
truststore.inject_into_ssl()
ROOT=Path(__file__).resolve().parents[3]
CASES=[
('tasks/configure-pod-container/configure-pod-configmap.md','如何把配置项通过环境变量和文件挂进应用容器？'),
('tasks/configure-pod-container/configure-liveness-readiness-startup-probes.md','怎样分别检查应用是否存活、是否就绪以及启动是否完成？'),
('tasks/configure-pod-container/assign-memory-resource.md','怎样为容器声明内存申请量和使用上限？'),
('tasks/configure-pod-container/assign-cpu-resource.md','如何限制一个容器可以使用的处理器资源？'),
('tasks/configure-pod-container/security-context.md','怎样让容器以指定的用户和组运行并控制提权权限？'),
('tasks/inject-data-application/define-command-argument-container.md','我要覆盖容器镜像的启动程序及其参数，应该怎样配置？'),
('tasks/inject-data-application/define-environment-variable-container.md','应用需要额外环境变量，如何在工作负载里设置？'),
('tasks/configure-pod-container/attach-handler-lifecycle-event.md','容器启动后和退出前怎样执行生命周期处理动作？'),
('tasks/configure-pod-container/share-process-namespace.md','同一个工作负载里的容器怎样共享进程视图以便排障？'),
('tasks/configure-pod-container/translate-compose-kubernetes.md','怎样把现有的 Docker Compose 应用描述转换成集群资源？'),
('tasks/configure-pod-container/configure-service-account.md','如何给运行中的应用指定服务身份？'),
('tasks/debug/debug-application/debug-pods.md','工作负载无法正常运行时，怎样查看事件和状态定位原因？'),
('tasks/debug/debug-application/debug-running-pod.md','怎样进入正在运行的容器执行调试命令并检查日志？'),
('tasks/debug/debug-application/debug-service.md','服务有地址却无法访问后端，应该按哪些步骤排查？'),
('tasks/debug/debug-application/get-shell-running-container.md','怎样在现有容器中获取交互式命令行？'),
('tasks/debug/debug-application/determine-reason-pod-failure.md','如何把应用终止时的诊断原因提供给集群管理者？'),
('tasks/access-application-cluster/port-forward-access-application-cluster.md','不对外暴露服务时，怎样从本机转发端口访问集群里的应用？'),
('tasks/access-application-cluster/connecting-frontend-backend.md','如何把前端应用连接到后端服务？'),
('tasks/run-application/run-stateless-application-deployment.md','怎样部署不保存本地状态的应用并管理副本？'),
('tasks/run-application/run-single-instance-stateful-application.md','如何为单实例数据库配备持久存储并运行它？'),
('tasks/job/automated-tasks-with-cron-jobs.md','怎样让批处理任务按照固定日历时间自动执行？'),
('tasks/job/coarse-parallel-processing-work-queue.md','多个工作者怎样从任务队列中取出工作并行处理？'),
('tasks/administer-cluster/namespaces.md','如何使用名字空间隔离多个团队的集群资源？'),
('tasks/administer-cluster/safely-drain-node.md','维护节点前，怎样安全地驱逐其上的工作负载？'),
('tasks/administer-cluster/manage-resources/memory-default-namespace.md','怎样为整个名字空间设置默认内存请求和限制？'),
('tasks/administer-cluster/manage-resources/cpu-default-namespace.md','如何为未声明处理器资源的容器设置默认值？'),
('tasks/administer-cluster/manage-resources/quota-memory-cpu-namespace.md','如何限制一个团队能申请的内存和处理器资源总量？'),
('concepts/storage/persistent-volumes.md','持久卷和持久卷申领如何绑定并在工作负载删除后保留数据？'),
('concepts/services-networking/network-policies.md','怎样控制哪些应用可以彼此通信并限制进出流量？'),
('concepts/configuration/secret.md','怎样管理不应放进普通配置文件中的口令和凭据？'),
]
def fetch(url):
    request=urllib.request.Request(url,headers={'User-Agent':'MemoWeave-local-evaluation/1'})
    try:
        with urllib.request.urlopen(request,timeout=60) as response:return response.read()
    except Exception as error:raise RuntimeError(f'Public document fetch failed: {url}') from error
def main():
    lock_path=ROOT/'evals/fixtures/public/retrieval-docs.lock.json'
    directory=ROOT/'data/public/raw/retrieval-kubernetes-zh';directory.mkdir(parents=True,exist_ok=True)
    revision_path=directory/'revision.json'
    if lock_path.exists():
        lock=json.loads(lock_path.read_text(encoding='utf8'));revision=lock['revision']
    elif revision_path.exists():
        revision=json.loads(revision_path.read_text(encoding='utf8'))['revision'];lock={'revision':revision}
    else:
        metadata=json.loads(fetch('https://api.github.com/repos/kubernetes/website/commits/main'));revision=metadata['sha'];lock={'revision':revision}
        revision_path.write_text(json.dumps({'revision':revision}),encoding='utf8')
    tree=json.loads(fetch(f'https://api.github.com/repos/kubernetes/website/git/trees/{revision}?recursive=1'))
    assert not tree.get('truncated')
    available={item['path']:item['sha'] for item in tree['tree'] if item['type']=='blob'}
    missing=[relative for relative,_ in CASES if 'content/zh-cn/docs/'+relative not in available]
    if missing:raise RuntimeError('Missing Chinese source paths: '+repr(missing))
    def acquire(case):
        relative,question=case;url=f'https://raw.githubusercontent.com/kubernetes/website/{revision}/content/zh-cn/docs/{relative}';path=directory/relative
        data=path.read_bytes() if path.exists() else fetch(url)
        blob=lambda value:hashlib.sha1(f'blob {len(value)}\0'.encode()+value).hexdigest()
        if blob(data)!=available['content/zh-cn/docs/'+relative]:data=fetch(url)
        assert blob(data)==available['content/zh-cn/docs/'+relative]
        data.decode('utf8');path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(data)
        return {'id':'kubernetes-zh-'+relative.replace('/','-').removesuffix('.md'),'repository_path':'content/zh-cn/docs/'+relative,'url':url,
            'relative_path':path.relative_to(ROOT).as_posix(),'sha256':hashlib.sha256(data).hexdigest(),'bytes':len(data),'query':question,
            'original_event_time':'unknown','license':'CC-BY-4.0','attribution':'The Kubernetes Authors, Kubernetes documentation contributors','project':0 if relative.startswith('tasks/configure-pod-container/') else 1}
    with ThreadPoolExecutor(max_workers=4) as pool:rows=list(pool.map(acquire,CASES))
    if 'assets' in lock:assert [(r['url'],r['sha256']) for r in rows]==[(r['url'],r['sha256']) for r in lock['assets']]
    license_url=f'https://raw.githubusercontent.com/kubernetes/website/{revision}/LICENSE'
    license_bytes=fetch(license_url);assert b'Attribution 4.0 International' in license_bytes
    (directory/'LICENSE').write_bytes(license_bytes)
    lock={'schema_version':1,'repository':'https://github.com/kubernetes/website','revision':revision,'license_notice':license_url,'license_sha256':hashlib.sha256(license_bytes).hexdigest(),
        'usage':'Unmodified source document bytes for local automated tests. Query labels authored for development; no Kubernetes commands executed. Preserve CC BY attribution.','assets':rows}
    lock_path.write_text(json.dumps(lock,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'documents':len(rows),'bytes':sum(r['bytes'] for r in rows),'revision':revision}))
if __name__=='__main__':main()
