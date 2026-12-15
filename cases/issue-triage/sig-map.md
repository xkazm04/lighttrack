Kubernetes SIG ownership map: which Special Interest Group owns which part of the project.
Generated from kubernetes/community sigs.yaml at commit 3d002c1bc595; one entry per SIG label.

sig/api-machinery (API Machinery): Covers all aspects of API server, API registration and discovery, generic API CRUD semantics, admission control, encoding/decoding, conversion, defaulting, persistence layer (etcd), OpenAPI, CustomResourceDefinition, garbage collection, and client libraries.
  Subprojects: cel-admission-webhook, component-base, control-plane-features, crdify, idl-schema-client-pipeline, json, kube-api-linter, kubernetes-clients, server-api-aggregation, server-binaries, server-crd, server-frameworks, server-sdk, universal-machinery, yaml.

sig/apps (Apps): Covers deploying and operating applications in Kubernetes. We focus on the developer and devops experience of running applications in Kubernetes. We discuss how to define and run apps in Kubernetes, demo relevant tools and projects, and discuss areas of friction that can lead to suggesting improvements or feature requests.
  Subprojects: agent-devops, agent-sandbox, application, examples, execution-hook, kjob, kompose, workload-class, workloads-api.

sig/architecture (Architecture): The Architecture SIG maintains and evolves the design principles of Kubernetes, and provides a consistent body of expertise necessary to ensure architectural consistency over time.
  Subprojects: admission-policies, ai-conformance, apisnoop, architecture-and-api-governance, code-organization, conformance-definition, enhancements, maintainer-tools, production-readiness, wg-device-management.

sig/auth (Auth): Covers improvements to Kubernetes authorization, authentication, and cluster security policy. "All I want is a secure system where it's easy to do anything I want. Is that so much to ask?" - [xkcd](https://xkcd.com/2044 "xkcd")
  Subprojects: audit-logging, authenticators, authorizers, certificates, encryption-at-rest, node-identity-and-isolation, policy-management, secrets-store-csi-driver, secrets-store-sync-controller, service-accounts, sig-auth-tools.

sig/autoscaling (Autoscaling): Covers development and maintenance of components for automated workload and node scaling in Kubernetes. This includes automated vertical and horizontal pod autoscaling (workload autoscaling), initial workload resource estimation, cluster-proportional system component autoscaling, and autoscaling of Kubernetes clusters themselves (node autoscaling).
  Subprojects: addon-resizer, cluster-autoscaler, horizontal-pod-autoscaler, karpenter, model-serving-signals, vertical-pod-autoscaler.

sig/cli (CLI): Covers kubectl and related tools. We focus on the development and standardization of the CLI framework and its dependencies, the establishment of conventions for writing CLI commands, POSIX compliance, and improving the command line tools from a developer and devops user experience and usability perspective.
  Subprojects: cli-experimental, cli-sdk, cli-utils, krew, krew-index, kubectl, kubectl-validate, kustomize.

sig/cloud-provider (Cloud Provider): Ensures that the Kubernetes ecosystem is evolving in a way that is neutral to all (public and private) cloud providers. It will be responsible for establishing standards and requirements that must be met by all providers to ensure optimal integration with Kubernetes.
  Subprojects: cloud-provider-extraction-migration, kro, kubernetes-cloud-provider, provider-alibaba-cloud, provider-aws, provider-azure, provider-gcp, provider-huaweicloud, provider-ibmcloud, provider-oci, provider-openstack, provider-vsphere.

sig/cluster-lifecycle (Cluster Lifecycle): The Cluster Lifecycle SIG examines how we should change Kubernetes to make it easier to manage and operate with a focus on cluster deployment and upgrades. Add our [calendar](https://calendar.google.com/calendar/u/0/embed?src=u5822lrl4q68ic1iakuvcpe7b4@group.calendar.google.com) to track when we have community meetings.
  Subprojects: cluster-addons, cluster-api, cluster-api-addon-provider-helm, cluster-api-ipam-provider-in-cluster, cluster-api-operator, cluster-api-provider-aws, cluster-api-provider-azure, cluster-api-provider-cloudstack, cluster-api-provider-digitalocean, cluster-api-provider-gcp, cluster-api-provider-ibmcloud, cluster-api-provider-kubemark, cluster-api-provider-kubevirt, cluster-api-provider-openstack, cluster-api-provider-vsphere, image-builder, kOps, karpenter-provider-cluster-api, kubeadm, kubespray, minikube.

sig/contributor-experience (Contributor Experience): Developing and sustaining a healthy community of contributors is critical to scaling the project and growing the ecosystem. We need to ensure our contributors are happy and productive, and that there are not bottlenecks hindering the project in, for example: feature velocity, community scaling, pull request latency, and absolute numbers of open pull requests and open issues.
  Subprojects: community, community-management, contributor-comms, contributors-documentation, devstats, elections, events, github-management, mentoring, slack-infra.

sig/docs (Docs): Covers documentation, doc processes, and doc publishing for Kubernetes.
  Subprojects: kubernetes-blog, localization, reference-docs, website.

sig/etcd (etcd): etcd is a production-ready store for building cloud-native distributed systems and managing cloud-native infrastructure via orchestrators like Kubernetes. Etcd should provide distributed system primitives** (such as distributed locking and leader election) that allow users to **create scalable, highly available and fault-tolerant systems. Etcd is the place to store the infrastructure configuration, not only as part of Kubernetes, but also as a standalone solution.
  Subprojects: auger, bbolt, cetcd, dbtester, discovery.etcd.io, discoveryserver, etcd, etcd-manager, etcd-operator, etcd-play, etcdlabs, gofail, govanityurls, jetcd, maintainers, protodoc, raft, website, zetcd.

sig/instrumentation (Instrumentation): Covers best practices for cluster observability through metrics, logging, events, and traces across all Kubernetes components and development of relevant components such as klog and kube-state-metrics. Coordinates metric requirements of different SIGs for other components through finding common APIs.
  Subprojects: custom-metrics-apiserver, instrumentation, instrumentation-addons, instrumentation-tools, klog, kube-state-metrics, kubernetes-mixin, metric-stability-framework, metrics, metrics-server, prometheus-adapter, resource-state-metrics, usage-metrics-collector.

sig/k8s-infra (K8s Infra): SIG K8s Infra is interested in the successful migration of ownership and management of all Kubernetes project infrastructure from the google.com GCP Organization (or elsewhere) to the CNCF, such that the Kubernetes project is able to sustainably operate itself without direct assistance from external vendors or entities. In other words, we seek to eradicate usage of the phrase "oh that's something that only an employee of Vendor X can do, we're blocked until they respond."
  Subprojects: community-images, k8s-infra-dns, k8s-infra-groups, k8s.io, porche, registry.k8s.io.

sig/multicluster (Multicluster): A Special Interest Group focused on solving common challenges related to the management of multiple Kubernetes clusters, and applications that exist therein. The SIG will be responsible for designing, discussing, implementing and maintaining API’s, tools and documentation related to multi-cluster administration and application management. This includes not only active automated approaches such as Cluster Federation, but also those that employ batch workflow-style continuous deployment systems like Spinnaker and others. Standalone building blocks for these and other similar systems (for example a cluster registry), and proposed changes to kubernetes core where appropriate will also be in scope.
  Subprojects: about-api, cluster-inventory-api, mcs-api, multicluster-runtime, sig-multicluster-site, work-api.

sig/network (Network): Covers networking in Kubernetes.
  Subprojects: cluster-proportional-autoscaler, cluster-proportional-vertical-autoscaler, external-dns, gateway-api, gateway-api-inference-extension, ingress, iptables-wrappers, kindnet, knftables, kube-agentic-networking, kube-dns, kubernetes-network-drivers, multi-network, network-policy, node-ipam-controller, node-local-dns, pod-networking.

sig/node (Node): SIG Node is responsible for the components that support the controlled interactions between pods and host resources.
  Subprojects: ci-testing, cri-api, cri-client, cri-streaming, cri-tools, dra-driver-google-tpu, dra-driver-nvidia-gpu, in-memory-node-liveness-detector, kernel-module-management, kubelet, node-api, node-feature-discovery, node-problem-detector, node-readiness-controller, resource-management, security profiles merger, security-profiles-operator, streaming.

sig/release (Release): Ensure quality Kubernetes releases
  Subprojects: Release Engineering, Release Team, SIG Release Process Documentation.

sig/scalability (Scalability): SIG Scalability is responsible for defining and driving scalability goals for Kubernetes. We also coordinate and contribute to general system-wide scalability and performance improvements (not falling into the charter of other individual SIGs) by driving large architectural changes and finding bottlenecks, as well as provide guidance and consultations about any scalability and performance related aspects of Kubernetes. <br/> We are actively working on finding and removing various scalability bottlenecks which should lead us towards pushing system's scalability higher. This may include going beyond 5k nodes in the future - although that's not our priority as of now, this is very deeply in our area of interest and we are happy to guide and collaborate on any efforts towards that goal as long as they are not sacrificing on overall Kubernetes architecture (by making it non-maintainable, non-understandable, etc.).
  Subprojects: inference-perf, kubernetes-scalability-and-performance-tests-and-validation, kubernetes-scalability-bottlenecks-detection, kubernetes-scalability-definition, kubernetes-scalability-governance, kubernetes-scalability-test-frameworks.

sig/scheduling (Scheduling): SIG Scheduling is responsible for the components that make Pod placement decisions.
  Subprojects: cluster-capacity, descheduler, dra-driver-topology, kube-scheduler-simulator, kube-scheduler-wasm-extension, kueue, kwok, scheduler, scheduler-library, scheduler-plugins.

sig/security (Security): SIG Security takes a community-building approach to improving security for end users, project maintainers, and the Kubernetes project itself. We work collaboratively across SIGs to advance security-related features, write and update documentation, and maintain security processes and tools for the benefit of all.
  Subprojects: security-audit, security-docs, security-self-assessments, security-tooling, sig-security.

sig/service-catalog: (no entry in sigs.yaml)

sig/storage (Storage): SIG Storage is responsible for ensuring that different types of file and block storage (whether ephemeral or persistent, local or remote) are available wherever a container is scheduled (including provisioning/creating, attaching, mounting, unmounting, detaching, and deleting of volumes), storage capacity management (container ephemeral storage usage, volume resizing, etc.), influencing scheduling of containers based on storage (data gravity, availability, etc.), and generic operations on storage (snapshoting, etc.).
  Subprojects: external-snapshot-metadata, external-storage, git-sync, gluster-provisioner, kubernetes-cosi, kubernetes-csi, mount-utils, nfs-provisioner, volume-populators, volumes.

sig/testing (Testing): Interested in how we can most effectively test Kubernetes. We're interested specifically in making it easier for the community to run tests and contribute test results, to ensure Kubernetes is stable across a variety of cluster configurations and cloud providers.
  Subprojects: Cloud Provider for KIND, boskos, e2e-framework, hydrophone, kind, ktesting, kubetest2, prow, randfill, sig-testing, test-infra, testgrid, testing-commons.

sig/ui (UI): Covers all things UI related. Efforts are centered around Headlamp: an easy-to-use and extensible Kubernetes web UI. It allows users to manage applications running in the cluster and troubleshoot them, as well as manage the cluster itself.
  Subprojects: headlamp.

sig/usability: (no entry in sigs.yaml)

sig/windows (Windows): Focuses on supporting Windows Node and scheduling Windows containers on Kubernetes.
  Subprojects: windows-gmsa, windows-operational-readiness, windows-samples, windows-service-proxy, windows-testing, windows-tools.
