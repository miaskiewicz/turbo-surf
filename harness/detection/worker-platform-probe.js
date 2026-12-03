(async () => {
  const source = `
    (async () => {
      const hints=await navigator.userAgentData.getHighEntropyValues(['architecture','bitness','model','platformVersion','uaFullVersion','fullVersionList','wow64','formFactors','unknown']);
      const own=value=>value.constructor.constructor('return typeof document')()==='undefined';
      const globals={};for(const key of ['navigator','performance']){try{Object.getOwnPropertyDescriptor(globalThis,key).get.call({});globals[key]='allowed'}catch(error){globals[key]=error.name}};
      const mark=performance.mark('start',{startTime:2,detail:{answer:42}});
      const done=new Promise(resolve=>{const observer=new PerformanceObserver(list=>{observer.disconnect();resolve(list.getEntries().map(entry=>[entry.entryType,entry.name,entry.duration]))});observer.observe({entryTypes:['measure']})});
      const measure=performance.measure('span',{start:'start',end:5});
      const records=await done;
      const cloneNames={};for(const [name,value] of Object.entries({navigator,uaData:navigator.userAgentData,performance,mark,measure,observer:new PerformanceObserver(()=>{})})){try{structuredClone(value);cloneNames[name]='allowed'}catch(error){cloneNames[name]=error.name}};
      let illegal=0;for(const Constructor of [WorkerNavigator,NavigatorUAData,Performance,PerformanceEntry,PerformanceMeasure,PerformanceObserverEntryList])try{new Constructor()}catch(error){if(error instanceof TypeError)illegal++}
      let brands=0;for(const prototype of [WorkerNavigator.prototype,NavigatorUAData.prototype])for(const key of Object.getOwnPropertyNames(prototype)){const get=Object.getOwnPropertyDescriptor(prototype,key).get;if(get)try{get.call({})}catch(error){if(error instanceof TypeError)brands++}}
      postMessage({inventory:{navigator:Object.getOwnPropertyNames(WorkerNavigator.prototype),performance:Object.getOwnPropertyNames(Performance.prototype)},behavior:{illegal,globals,cloneNames,
        identity:navigator.appCodeName==='Mozilla'&&navigator.appName==='Netscape'&&navigator.product==='Gecko',
        ua:navigator.appVersion===navigator.userAgent.replace(/^Mozilla\\//,''),
        language:navigator.language===navigator.languages[0],frozen:Object.isFrozen(navigator.languages),
        brands:brands>10,high:typeof hints.architecture==='string'&&typeof hints.bitness==='string'&&!('unknown'in hints),
        realm:[navigator,navigator.languages,navigator.userAgentData,hints,hints.brands,performance,mark,mark.detail,measure].every(own),
        detail:mark.detail.answer,duration:measure.duration,records,
        hidden:[typeof window,typeof document,typeof navigator.webdriver,typeof navigator.plugins]}});
    })().catch(error=>postMessage({error:error.message}));
  `;
  return await new Promise((resolve, reject) => {
    const worker = new Worker(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
    worker.onmessage = ({ data }) => {
      worker.terminate();
      resolve(data);
    };
    worker.onerror = (event) => {
      worker.terminate();
      reject(new Error(event.message));
    };
  });
})();
