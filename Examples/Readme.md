👋 Welcome to the Examples folder! Here, you'll find a collection of examples and use cases demonstrating various features and functionalities of the project.

You may need to set the prometheus source manually. By default the Prometheus address used in the following examples is `http://localhost:9090` or `http://prometheus:9090`

| Example |  Description|
|-----|-------------|
|run-with-docker| This example includes a basic example pipeline using **CortexBrain Identity** and **Metrics** components. Metrics are scraped by Prometheus and visualized using a custom Grafana dashboard|
|run-with-docker-gpu| This example includes a basic example pipeline using **CortexBrain Identity** and **Metrics** components. GPU data are provided by the **NVIDIA-DCGM** exporter. Metrics are scraped by Prometheus and visualized using a custom Grafana dashboard|