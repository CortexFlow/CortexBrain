👋 Welcome to the Examples folder! Here, you'll find a collection of examples and use cases demonstrating various features and functionalities of the project.

You may need to set the prometheus source manually. By default the Prometheus address used in the following examples is `http://localhost:9090` or `http://prometheus:9090`

| Example |  Description|
|-----|-------------|
|run-with-docker| This example includes a basic example pipeline using **CortexBrain Identity** and **Metrics** components. Metrics are scraped by Prometheus and visualized using a custom Grafana dashboard|
|run-with-docker-gpu| This example includes a basic example pipeline using **CortexBrain Identity** and **Metrics** components. GPU data are provided by the **NVIDIA-DCGM** exporter. Metrics are scraped by Prometheus and visualized using a custom Grafana dashboard|
|minikube| This example includes a basic minikube setup to test CortexBrain components using **Minikube**. Includes **CortexBrain Identity** and **CortexBrain Metrics** components setup, basic RBAC setup and a simple chaos injection setup using **Chaos Mesh**. As the other examples metrics are scraped by Prometheus and visualized using Grafana|
|opencode-observability | An example of coding agent observability. Deploys **CortexBrain Identity** and **CortexBrain Metrics** to observe **opencode** HTTPs traffic. Right now it's limited to the HTTPS1.x traffic, will be updated soon to include also HTTPS2 and HTTPS3 observability|